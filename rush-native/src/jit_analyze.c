#include "jit.h"
#include "runtime.h"

#include <math.h>
#include <sched.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static JitType jt_simple(JitTypeKind k) {
    return (JitType){.kind = k, .spec_id = -1, .env_template_id = -1};
}

static int32_t alloc_closure_template(JitProgramPlan *plan, uint16_t chunk_id, uint8_t uv_count) {
    if (plan->template_count == plan->template_cap) {
        plan->template_cap = plan->template_cap ? plan->template_cap * 2 : 16;
        plan->closure_templates = realloc(plan->closure_templates, plan->template_cap * sizeof(JitClosureTemplate));
    }
    int32_t id = (int32_t)plan->template_count++;
    plan->closure_templates[id] = (JitClosureTemplate){
        .chunk_id = chunk_id,
        .upval_count = uv_count,
    };
    return id;
}

static size_t closure_extract_upvals(const JitProgramPlan *plan, JitType cl, JitType *out_uvs) {
    if (cl.env_template_id >= 0 && (size_t)cl.env_template_id < plan->template_count) {
        const JitClosureTemplate *tpl = &plan->closure_templates[cl.env_template_id];
        if (tpl->upval_count > 0) {
            memcpy(out_uvs, tpl->upval_types, tpl->upval_count * sizeof(JitType));
        }
        return tpl->upval_count;
    }
    for (uint8_t ui = 0; ui < cl.stage_count; ui++) {
        out_uvs[ui] = jt_simple((JitTypeKind)cl.stages[ui].spec_id);
        out_uvs[ui].aux_id = (uint16_t)cl.stages[ui].closure_chunk_id;
    }
    return cl.stage_count;
}

size_t rush_jit_type_slots(const JitProgramPlan *plan, JitType t) {
    switch (t.kind) {
        case JIT_VOID: return 0;
        case JIT_NULL:
        case JIT_BOOL:
        case JIT_INT:
        case JIT_FLOAT:
        case JIT_CLOSURE:
        case JIT_ARENA:
        case JIT_STR_CONST:
        case JIT_TASK:
            return 1;
        case JIT_VEC2: return 2;
        case JIT_VEC3: return 3;
        case JIT_VEC4: return 4;
        case JIT_RANGE: return 3;
        case JIT_PIPELINE: return 3u + (size_t)t.stage_count;
        case JIT_STRUCT:
            return plan->structs[t.aux_id].total_slots;
    }
    return 0;
}

bool rush_jit_types_equal(JitType a, JitType b) {
    if (a.kind != b.kind) return false;
    switch (a.kind) {
        case JIT_STRUCT: return a.aux_id == b.aux_id;
        case JIT_CLOSURE: return a.aux_id == b.aux_id && a.spec_id == b.spec_id && a.env_template_id == b.env_template_id;
        case JIT_ARENA: return a.arena_cap == b.arena_cap;
        case JIT_TASK: return a.elem_kind == b.elem_kind;
        case JIT_PIPELINE:
            if (a.elem_kind != b.elem_kind || a.stage_count != b.stage_count) return false;
            for (uint8_t i = 0; i < a.stage_count; i++) {
                if (a.stages[i].kind != b.stages[i].kind || a.stages[i].spec_id != b.stages[i].spec_id) {
                    return false;
                }
            }
            return true;
        default: return true;
    }
}

static bool is_num(JitType t) {
    return t.kind == JIT_INT || t.kind == JIT_FLOAT;
}

static bool is_vec(JitType t) {
    return t.kind == JIT_VEC2 || t.kind == JIT_VEC3 || t.kind == JIT_VEC4;
}

static bool is_spawn_ret_ok(JitType t) {
    return t.kind == JIT_NULL || t.kind == JIT_BOOL || t.kind == JIT_INT ||
           t.kind == JIT_FLOAT || is_vec(t);
}

static bool chunk_has_set_upval(const RushChunk *c) {
    if (!c) return false;
    for (size_t i = 0; i < c->code_len; i++) {
        if (c->code[i].op == OP_SET_UPVAL) return true;
    }
    return false;
}

static JitType promote_num(JitType a, JitType b) {
    if (a.kind == JIT_FLOAT || b.kind == JIT_FLOAT) return jt_simple(JIT_FLOAT);
    return jt_simple(JIT_INT);
}

static JitType val_to_jit_type(RushVal v) {
    if (rush_is_null(v)) return jt_simple(JIT_NULL);
    if (rush_is_bool(v)) return jt_simple(JIT_BOOL);
    if (rush_is_int(v)) return jt_simple(JIT_INT);
    if (rush_is_float(v)) return jt_simple(JIT_FLOAT);
    if (rush_is_obj_kind(v, OBJ_VEC)) {
        uint32_t d = ((RushObjVec *)rush_as_obj(v))->vec.dim;
        return jt_simple(d == 2 ? JIT_VEC2 : d == 3 ? JIT_VEC3 : JIT_VEC4);
    }
    if (rush_is_obj_kind(v, OBJ_STR)) return jt_simple(JIT_STR_CONST);
    return jt_simple(JIT_VOID);
}

static bool swizzle_result_type(JitType vec_ty, const char *name, JitType *out) {
    if (!is_vec(vec_ty)) return false;
    size_t dim = vec_ty.kind == JIT_VEC2 ? 2 : vec_ty.kind == JIT_VEC3 ? 3 : 4;
    size_t len = strlen(name);
    if (len == 0 || len > 4) return false;
    bool col0 = false;
    for (size_t i = 0; i < len; i++) {
        char c = name[i];
        bool col = false;
        size_t lane = 99;
        if (c == 'x') { col = false; lane = 0; }
        else if (c == 'y') { col = false; lane = 1; }
        else if (c == 'z') { col = false; lane = 2; }
        else if (c == 'w') { col = false; lane = 3; }
        else if (c == 'r') { col = true; lane = 0; }
        else if (c == 'g') { col = true; lane = 1; }
        else if (c == 'b') { col = true; lane = 2; }
        else if (c == 'a') { col = true; lane = 3; }
        if (lane >= dim || (i > 0 && col != col0)) return false;
        if (i == 0) col0 = col;
    }
    if (len == 1) *out = jt_simple(JIT_FLOAT);
    else if (len == 2) *out = jt_simple(JIT_VEC2);
    else if (len == 3) *out = jt_simple(JIT_VEC3);
    else *out = jt_simple(JIT_VEC4);
    return true;
}

static int32_t analyze_fn(
    JitProgramPlan *plan,
    const RushChunk *chunk,
    const JitType *args,
    size_t argc,
    const JitType *upvals,
    size_t uv_count
);

static JitFuncSpec *find_or_create_spec(
    JitProgramPlan *plan,
    const RushChunk *chunk,
    const JitType *args,
    size_t argc,
    const JitType *upvals,
    size_t uv_count,
    bool *out_existing
) {
    for (size_t i = 0; i < plan->spec_count; i++) {
        JitFuncSpec *sp = plan->specs[i];
        if (sp->chunk != chunk || sp->arg_count != argc || sp->upval_count != uv_count) continue;
        bool eq = true;
        for (size_t j = 0; j < argc; j++) {
            if (!rush_jit_types_equal(sp->arg_types[j], args[j])) { eq = false; break; }
        }
        if (!eq) continue;
        for (size_t j = 0; j < uv_count; j++) {
            if (!rush_jit_types_equal(sp->upval_types[j], upvals[j])) { eq = false; break; }
        }
        if (eq) {
            *out_existing = true;
            return sp;
        }
    }

    if (plan->spec_count == plan->spec_cap) {
        plan->spec_cap = plan->spec_cap ? plan->spec_cap * 2 : 16;
        plan->specs = realloc(plan->specs, plan->spec_cap * sizeof(JitFuncSpec *));
    }
    JitFuncSpec *sp = calloc(1, sizeof(JitFuncSpec));
    sp->spec_id = (uint32_t)plan->spec_count;
    sp->chunk = chunk;
    sp->arg_count = argc;
    if (argc > 0) memcpy(sp->arg_types, args, argc * sizeof(JitType));
    sp->upval_count = uv_count;
    if (uv_count > 0) memcpy(sp->upval_types, upvals, uv_count * sizeof(JitType));
    for (size_t pc = 0; pc < chunk->code_len; pc++) {
        if (chunk->code[pc].op == OP_GET_UPVAL || chunk->code[pc].op == OP_SET_UPVAL) {
            uint16_t u = chunk->code[pc].a;
            if (u < JIT_MAX_UPVALS) sp->upval_used[u] = true;
        }
    }
    sp->block_starts = calloc(chunk->code_len ? chunk->code_len : 1, sizeof(bool));
    sp->states = calloc(chunk->code_len ? chunk->code_len : 1, sizeof(JitInsnState));
    sp->resolved = calloc(chunk->code_len ? chunk->code_len : 1, sizeof(JitResolvedOp));
    plan->specs[plan->spec_count++] = sp;
    *out_existing = false;
    return sp;
}

static bool merge_state(JitInsnState *dst, const JitInsnState *src, bool *out_changed) {
    if (!dst->reachable) {
        *dst = *src;
        dst->reachable = true;
        *out_changed = true;
        return true;
    }
    if (dst->stack_len != src->stack_len) return false;
    for (size_t i = 0; i < dst->stack_len; i++) {
        if (!rush_jit_types_equal(dst->stack[i], src->stack[i])) return false;
        if (dst->stack_exact_int[i] && !src->stack_exact_int[i]) {
            dst->stack_exact_int[i] = false;
            *out_changed = true;
        }
    }
    for (size_t i = 0; i < JIT_MAX_LOCALS; i++) {
        if (dst->local_init[i] && (!src->local_init[i] || !rush_jit_types_equal(dst->locals[i], src->locals[i]))) {
            dst->local_init[i] = false;
            *out_changed = true;
        }
    }
    return true;
}

static int32_t analyze_fn(
    JitProgramPlan *plan,
    const RushChunk *chunk,
    const JitType *args,
    size_t argc,
    const JitType *upvals,
    size_t uv_count
) {
    if (chunk->arity != argc || chunk->local_count > JIT_MAX_LOCALS || uv_count > JIT_MAX_UPVALS) {
        return -1;
    }
    bool existing = false;
    JitFuncSpec *sp = find_or_create_spec(plan, chunk, args, argc, upvals, uv_count, &existing);
    if (existing) {
        if (!sp->needs_reanalysis || sp->in_progress) {
            return (int32_t)sp->spec_id;
        }
        sp->needs_reanalysis = false;
    }

    sp->in_progress = true;

    /* Discover basic block starts */
    if (chunk->code_len == 0) { sp->in_progress = false; return -1; }
    sp->block_starts[0] = true;
    for (size_t pc = 0; pc < chunk->code_len; pc++) {
        RushInstr ins = chunk->code[pc];
        switch (ins.op) {
            case OP_JMP:
                if (ins.b < chunk->code_len) sp->block_starts[ins.b] = true;
                if (pc + 1 < chunk->code_len) sp->block_starts[pc + 1] = true;
                break;
            case OP_JMP_IF_FALSE:
            case OP_JMP_IF_TRUE:
            case OP_JMP_IF_FALSE_PEEK:
            case OP_JMP_IF_TRUE_PEEK:
            case OP_COALESCE_SOME:
            case OP_FOR_STEP:
            case OP_MATCH_PAT:
                if (ins.b < chunk->code_len) sp->block_starts[ins.b] = true;
                if (pc + 1 < chunk->code_len) sp->block_starts[pc + 1] = true;
                break;
            case OP_RETURN:
                if (pc + 1 < chunk->code_len) sp->block_starts[pc + 1] = true;
                break;
            default:
                break;
        }
    }

    for (int pass = 0; pass < 4; pass++) {
        bool needs_retry = false;
        memset(sp->states, 0, chunk->code_len * sizeof(JitInsnState));
        memset(sp->resolved, 0, chunk->code_len * sizeof(JitResolvedOp));

        JitInsnState init = {0};
        init.reachable = true;
        for (size_t i = 0; i < argc; i++) {
            init.locals[i] = args[i];
            init.local_init[i] = true;
        }
        sp->states[0] = init;

        /* Worklist over CFG blocks (forward propagation in PC order, repeated until fixed point) */
        size_t q_cap = chunk->code_len * 4 + 32;
        size_t *queue = calloc(q_cap, sizeof(size_t));
        bool *in_queue = calloc(chunk->code_len, sizeof(bool));
        size_t qh = 0, qt = 0;
        queue[qt++] = 0;
        in_queue[0] = true;

        bool failed = false;
        while (qh < qt && !failed) {
            size_t pc = queue[qh++];
            in_queue[pc] = false;
            JitInsnState st = sp->states[pc];
            if (!st.reachable) continue;

            while (pc < chunk->code_len && !failed) {
                if (pc > 0 && sp->block_starts[pc] && sp->states[pc].reachable) {
                    /* Ensure exact state at block start */
                    bool changed = false;
                    if (!merge_state(&sp->states[pc], &st, &changed)) { failed = true; break; }
                    st = sp->states[pc];
                } else {
                    sp->states[pc] = st;
                }

                RushInstr ins = chunk->code[pc];
                bool advance_fallthrough = true;
                size_t branch_target = SIZE_MAX;

                switch ((RushOpcode)ins.op) {
                    case OP_CONST: {
                        RushVal cv = chunk->constants[ins.b];
                        JitType t = val_to_jit_type(cv);
                        if (t.kind == JIT_VOID || st.stack_len >= JIT_MAX_STACK) { failed = true; break; }
                        st.stack[st.stack_len] = t;
                        st.stack_exact_int[st.stack_len] = false;
                        if (t.kind == JIT_FLOAT) {
                            double d = rush_as_float(cv);
                            if (isfinite(d) && trunc(d) == d && fabs(d) <= 9007199254740991.0) {
                                st.stack_exact_int[st.stack_len] = true;
                            }
                        }
                        st.stack_len++;
                        break;
                    }
                    case OP_NULL:
                        if (st.stack_len >= JIT_MAX_STACK) { failed = true; break; }
                        st.stack_exact_int[st.stack_len] = false;
                        st.stack[st.stack_len++] = jt_simple(JIT_NULL);
                        break;
                    case OP_TRUE:
                    case OP_FALSE:
                        if (st.stack_len >= JIT_MAX_STACK) { failed = true; break; }
                        st.stack_exact_int[st.stack_len] = false;
                        st.stack[st.stack_len++] = jt_simple(JIT_BOOL);
                        break;
                    case OP_POP:
                        if (st.stack_len == 0) { failed = true; break; }
                        st.stack_len--;
                        break;
                    case OP_DUP:
                        if (st.stack_len == 0 || st.stack_len >= JIT_MAX_STACK) { failed = true; break; }
                        st.stack[st.stack_len] = st.stack[st.stack_len - 1];
                        st.stack_exact_int[st.stack_len] = st.stack_exact_int[st.stack_len - 1];
                        st.stack_len++;
                        break;
                    case OP_GET_LOCAL:
                        if (ins.a >= JIT_MAX_LOCALS || !st.local_init[ins.a] || st.stack_len >= JIT_MAX_STACK) {
                            failed = true;
                            break;
                        }
                        st.stack_exact_int[st.stack_len] = false;
                        st.stack[st.stack_len++] = st.locals[ins.a];
                        break;
                    case OP_SET_LOCAL:
                        if (ins.a >= JIT_MAX_LOCALS || st.stack_len == 0) { failed = true; break; }
                        st.locals[ins.a] = st.stack[st.stack_len - 1];
                        st.local_init[ins.a] = true;
                        if (sp->captured_locals[ins.a]) {
                            sp->local_cell_types[ins.a] = st.locals[ins.a];
                        }
                        break;
                    case OP_INIT_CELL:
                        if (chunk->captured_locals && ins.a < chunk->captured_cap &&
                            chunk->captured_locals[ins.a]) {
                            sp->captured_locals[ins.a] = true;
                        }
                        break;
                    case OP_GET_UPVAL:
                        if (ins.a >= uv_count || upvals[ins.a].kind == JIT_VOID || st.stack_len >= JIT_MAX_STACK) {
                            failed = true;
                            break;
                        }
                        st.stack_exact_int[st.stack_len] = false;
                        st.stack[st.stack_len++] = upvals[ins.a];
                        break;
                    case OP_SET_UPVAL:
                        if (ins.a >= uv_count || st.stack_len == 0 ||
                            !rush_jit_types_equal(upvals[ins.a], st.stack[st.stack_len - 1])) {
                            failed = true;
                            break;
                        }
                        break;
                    case OP_ADD_LOCAL_IMM: {
                        if (ins.a >= JIT_MAX_LOCALS || !st.local_init[ins.a]) { failed = true; break; }
                        JitType lt = st.locals[ins.a];
                        JitType ct = val_to_jit_type(chunk->constants[ins.b]);
                        if (!is_num(lt) || !is_num(ct)) { failed = true; break; }
                        JitType rt = promote_num(lt, ct);
                        st.locals[ins.a] = rt;
                        if (st.stack_len >= JIT_MAX_STACK) { failed = true; break; }
                        st.stack_exact_int[st.stack_len] = false;
                        st.stack[st.stack_len++] = rt;
                        break;
                    }
                    case OP_COERCE_INT_LOCAL:
                        if (ins.a >= JIT_MAX_LOCALS || !st.local_init[ins.a] || !is_num(st.locals[ins.a])) {
                            failed = true;
                            break;
                        }
                        st.locals[ins.a] = jt_simple(JIT_INT);
                        break;
                    case OP_COERCE_INT:
                        if (st.stack_len == 0 || !is_num(st.stack[st.stack_len - 1])) { failed = true; break; }
                        st.stack[st.stack_len - 1] = jt_simple(JIT_INT);
                        break;
                    case OP_MAKE_CLOSURE: {
                        const RushChunk *fn = plan->bc->chunks[ins.b];
                        if (fn->upval_len > JIT_MAX_UPVALS || st.stack_len >= JIT_MAX_STACK) {
                            failed = true;
                            break;
                        }
                        JitType c_uvs[JIT_MAX_UPVALS];
                        int32_t tpl_id = alloc_closure_template(plan, (uint16_t)ins.b, (uint8_t)fn->upval_len);
                        for (size_t i = 0; i < fn->upval_len; i++) {
                            RushUpvalDesc d = fn->upvalues[i];
                            if (d.is_local) {
                                sp->captured_locals[d.index] = true;
                                if (!st.local_init[d.index]) {
                                    /* Forward self-capture in hoisted STMT_FN_DECL followed by OP_SET_LOCAL */
                                    if (pc + 1 < chunk->code_len && chunk->code[pc + 1].op == OP_SET_LOCAL &&
                                        chunk->code[pc + 1].a == d.index) {
                                        c_uvs[i] = (JitType){
                                            .kind = JIT_CLOSURE,
                                            .aux_id = (uint16_t)ins.b,
                                            .spec_id = -1,
                                            .env_template_id = tpl_id,
                                        };
                                    } else {
                                        failed = true;
                                        break;
                                    }
                                } else {
                                    c_uvs[i] = st.locals[d.index];
                                    sp->local_cell_types[d.index] = c_uvs[i];
                                }
                            } else {
                                if (d.index >= uv_count) { failed = true; break; }
                                c_uvs[i] = upvals[d.index];
                            }
                        }
                        if (failed) break;
                        if (fn->upval_len > 0) {
                            memcpy(plan->closure_templates[tpl_id].upval_types, c_uvs, fn->upval_len * sizeof(JitType));
                        }
                        JitType ct = {
                            .kind = JIT_CLOSURE,
                            .aux_id = (uint16_t)ins.b,
                            .spec_id = -1,
                            .env_template_id = tpl_id,
                        };
                        if (fn->arity == 0) {
                            int32_t sid = analyze_fn(plan, fn, NULL, 0, c_uvs, fn->upval_len);
                            if (sid >= 0 && plan->specs[sid]->return_type.kind != JIT_VOID) ct.spec_id = sid;
                        }
                        ct.stage_count = (uint8_t)(fn->upval_len <= JIT_MAX_STAGES ? fn->upval_len : 0);
                        for (size_t i = 0; i < ct.stage_count; i++) {
                            ct.stages[i].spec_id = (int32_t)c_uvs[i].kind;
                            ct.stages[i].closure_chunk_id = c_uvs[i].aux_id;
                        }
                        st.stack_exact_int[st.stack_len] = false;
                        st.stack[st.stack_len++] = ct;
                        break;
                    }
                    case OP_ADD:
                    case OP_SUB:
                    case OP_MUL:
                    case OP_DIV:
                    case OP_MOD:
                    case OP_POW: {
                        if (st.stack_len < 2) { failed = true; break; }
                        bool rex = st.stack_exact_int[st.stack_len - 1];
                        bool lex = st.stack_exact_int[st.stack_len - 2];
                        JitType r = st.stack[--st.stack_len];
                        JitType l = st.stack[--st.stack_len];
                        st.stack_exact_int[st.stack_len] = false;
                        if (is_num(l) && is_num(r)) {
                            JitType res = promote_num(l, r);
                            if (ins.op == OP_POW) {
                                res = jt_simple(JIT_FLOAT);
                            } else if ((l.kind == JIT_INT && r.kind == JIT_FLOAT && rex) ||
                                       (r.kind == JIT_INT && l.kind == JIT_FLOAT && lex)) {
                                res = jt_simple(JIT_INT);
                            }
                            st.stack[st.stack_len++] = res;
                        } else if (is_vec(l) && is_vec(r) && l.kind == r.kind && ins.op != OP_MOD && ins.op != OP_POW) {
                            st.stack[st.stack_len++] = l;
                        } else if (is_vec(l) && is_num(r) && (ins.op == OP_MUL || ins.op == OP_DIV)) {
                            st.stack[st.stack_len++] = l;
                        } else if (is_num(l) && is_vec(r) && ins.op == OP_MUL) {
                            st.stack[st.stack_len++] = r;
                        } else {
                            failed = true;
                        }
                        break;
                    }
                    case OP_BIT_AND:
                    case OP_BIT_OR:
                    case OP_BIT_XOR:
                    case OP_SHL:
                    case OP_SHR: {
                        if (st.stack_len < 2) { failed = true; break; }
                        JitType r = st.stack[--st.stack_len];
                        JitType l = st.stack[--st.stack_len];
                        if (!is_num(l) || !is_num(r)) { failed = true; break; }
                        st.stack[st.stack_len++] = jt_simple(JIT_INT);
                        break;
                    }
                    case OP_NEG:
                    case OP_POS: {
                        if (st.stack_len == 0) { failed = true; break; }
                        JitType t = st.stack[st.stack_len - 1];
                        if (!is_num(t) && !(ins.op == OP_NEG && is_vec(t))) { failed = true; break; }
                        break;
                    }
                    case OP_NOT: {
                        if (st.stack_len == 0 || st.stack[st.stack_len - 1].kind != JIT_BOOL) {
                            failed = true;
                            break;
                        }
                        break;
                    }
                    case OP_BIT_NOT: {
                        if (st.stack_len == 0 || !is_num(st.stack[st.stack_len - 1])) {
                            failed = true;
                            break;
                        }
                        st.stack[st.stack_len - 1] = jt_simple(JIT_INT);
                        break;
                    }
                    case OP_EQ:
                    case OP_NEQ:
                    case OP_LT:
                    case OP_LE:
                    case OP_GT:
                    case OP_GE: {
                        if (st.stack_len < 2) { failed = true; break; }
                        JitType r = st.stack[--st.stack_len];
                        JitType l = st.stack[--st.stack_len];
                        bool ok_cmp = (is_num(l) && is_num(r)) ||
                                      ((ins.op == OP_EQ || ins.op == OP_NEQ) &&
                                       ((l.kind == JIT_BOOL && r.kind == JIT_BOOL) ||
                                        (l.kind == JIT_NULL && r.kind == JIT_NULL)));
                        if (!ok_cmp) { failed = true; break; }
                        st.stack_exact_int[st.stack_len] = false;
                        st.stack[st.stack_len++] = jt_simple(JIT_BOOL);
                        break;
                    }
                    case OP_JMP:
                        branch_target = ins.b;
                        advance_fallthrough = false;
                        break;
                    case OP_JMP_IF_FALSE:
                    case OP_JMP_IF_TRUE: {
                        if (st.stack_len == 0 || st.stack[st.stack_len - 1].kind != JIT_BOOL) {
                            failed = true;
                            break;
                        }
                        st.stack_len--;
                        branch_target = ins.b;
                        break;
                    }
                    case OP_JMP_IF_FALSE_PEEK:
                    case OP_JMP_IF_TRUE_PEEK: {
                        if (st.stack_len == 0 || st.stack[st.stack_len - 1].kind != JIT_BOOL) {
                            failed = true;
                            break;
                        }
                        branch_target = ins.b;
                        break;
                    }
                    case OP_REQUIRE_BOOL:
                        if (st.stack_len == 0 || st.stack[st.stack_len - 1].kind != JIT_BOOL) {
                            failed = true;
                            break;
                        }
                        break;
                    case OP_FOR_PREP: {
                        if (st.stack_len == 0 || st.stack[st.stack_len - 1].kind != JIT_RANGE ||
                            ins.a >= JIT_MAX_LOCALS) {
                            failed = true;
                            break;
                        }
                        st.stack_len--;
                        st.locals[ins.a] = jt_simple(JIT_RANGE);
                        st.local_init[ins.a] = true;
                        break;
                    }
                    case OP_FOR_STEP: {
                        if (ins.a >= JIT_MAX_LOCALS || !st.local_init[ins.a] ||
                            st.locals[ins.a].kind != JIT_RANGE || st.stack_len >= JIT_MAX_STACK) {
                            failed = true;
                            break;
                        }
                        /* Branch when exhausted (stack stays same), fallthrough pushes float loop var */
                        branch_target = ins.b;
                        /* Queue branch BEFORE pushing loop var */
                        if (branch_target < chunk->code_len) {
                            bool changed = false;
                            if (!merge_state(&sp->states[branch_target], &st, &changed)) { failed = true; break; }
                            if (changed && !in_queue[branch_target]) {
                                if (qt == q_cap) {
                                    q_cap *= 2;
                                    queue = realloc(queue, q_cap * sizeof(size_t));
                                }
                                queue[qt++] = branch_target;
                                in_queue[branch_target] = true;
                            }
                            branch_target = SIZE_MAX;
                        }
                        st.stack_exact_int[st.stack_len] = false;
                        st.stack[st.stack_len++] = jt_simple(JIT_FLOAT);
                        break;
                    }
                    case OP_BUILD_STRUCT: {
                        if (ins.imm8 != 0 || ins.a >= plan->struct_count) { failed = true; break; }
                        JitStructLayout *sl = &plan->structs[ins.a];
                        if (st.stack_len < sl->desc->field_count) { failed = true; break; }
                        size_t base = st.stack_len - sl->desc->field_count;
                        uint16_t off = 0;
                        for (size_t fi = 0; fi < sl->desc->field_count; fi++) {
                            JitType ft = st.stack[base + fi];
                            if (ft.kind == JIT_STRUCT || ft.kind == JIT_RANGE || ft.kind == JIT_PIPELINE) {
                                failed = true;
                                break;
                            }
                            sl->field_types[fi] = ft;
                            sl->field_offsets[fi] = off;
                            off += (uint16_t)rush_jit_type_slots(plan, ft);
                        }
                        if (failed) break;
                        sl->total_slots = off;
                        sl->jit_supported = true;
                        st.stack_len = base;
                        st.stack[st.stack_len++] = (JitType){.kind = JIT_STRUCT, .aux_id = ins.a, .spec_id = -1};
                        break;
                    }
                    case OP_GET_FIELD: {
                        if (st.stack_len == 0) { failed = true; break; }
                        JitType obj = st.stack[--st.stack_len];
                        const char *fname = ((RushObjStr *)rush_as_obj(chunk->constants[ins.b]))->data;
                        if (is_vec(obj)) {
                            JitType sw;
                            if (!swizzle_result_type(obj, fname, &sw)) { failed = true; break; }
                            st.stack[st.stack_len++] = sw;
                            break;
                        }
                        if (obj.kind == JIT_STRUCT) {
                            const JitStructLayout *sl = &plan->structs[obj.aux_id];
                            int found = -1;
                            for (size_t fi = 0; fi < sl->desc->field_count; fi++) {
                                if (strcmp(sl->desc->fields[fi], fname) == 0) {
                                    found = (int)fi;
                                    break;
                                }
                            }
                            if (found < 0) { failed = true; break; }
                            sp->resolved[pc].field_slot_offset = sl->field_offsets[found];
                            sp->resolved[pc].field_slot_count = (uint16_t)rush_jit_type_slots(plan, sl->field_types[found]);
                            sp->resolved[pc].field_type = sl->field_types[found];
                            st.stack[st.stack_len++] = sl->field_types[found];
                            break;
                        }
                        failed = true;
                        break;
                    }
                    case OP_CALL_SELF:
                    case OP_TAIL_CALL_SELF: {
                        size_t c_argc = ins.a;
                        if (st.stack_len < c_argc) { failed = true; break; }
                        size_t base = st.stack_len - c_argc;
                        bool same_args = (c_argc == argc);
                        for (size_t i = 0; i < c_argc && same_args; i++) {
                            if (!rush_jit_types_equal(st.stack[base + i], args[i])) same_args = false;
                        }
                        st.stack_len = base;
                        if (chunk->is_async && chunk_has_set_upval(chunk)) { failed = true; break; }
                        if (same_args) {
                            sp->resolved[pc].kind = chunk->is_async ? JIT_RES_SPAWN : JIT_RES_SELF;
                            sp->resolved[pc].target_spec_id = (int32_t)sp->spec_id;
                            if (sp->return_type.kind != JIT_VOID) {
                                if (chunk->is_async && !is_spawn_ret_ok(sp->return_type)) { failed = true; break; }
                                st.stack_exact_int[st.stack_len] = false;
                                st.stack[st.stack_len++] = chunk->is_async
                                    ? (JitType){.kind = JIT_TASK, .elem_kind = sp->return_type.kind, .spec_id = -1}
                                    : sp->return_type;
                            } else {
                                needs_retry = true;
                                advance_fallthrough = false;
                            }
                        } else {
                            int32_t sid = analyze_fn(plan, chunk, &st.stack[base], c_argc, upvals, uv_count);
                            if (sid < 0 || plan->specs[sid]->return_type.kind == JIT_VOID) { failed = true; break; }
                            JitType rty = plan->specs[sid]->return_type;
                            if (chunk->is_async && !is_spawn_ret_ok(rty)) { failed = true; break; }
                            sp->resolved[pc].kind = chunk->is_async ? JIT_RES_SPAWN : JIT_RES_DIRECT;
                            sp->resolved[pc].target_spec_id = sid;
                            st.stack_exact_int[st.stack_len] = false;
                            st.stack[st.stack_len++] = chunk->is_async
                                ? (JitType){.kind = JIT_TASK, .elem_kind = rty.kind, .spec_id = -1}
                                : rty;
                        }
                        break;
                    }
                    case OP_CALL:
                    case OP_TAIL_CALL: {
                        size_t c_argc = ins.a;
                        if (st.stack_len < c_argc + 1) { failed = true; break; }
                        size_t callee_idx = st.stack_len - c_argc - 1;
                        JitType callee = st.stack[callee_idx];
                        if (callee.kind != JIT_CLOSURE) { failed = true; break; }
                        const RushChunk *tchunk = plan->bc->chunks[callee.aux_id];
                        if (tchunk->is_async && chunk_has_set_upval(tchunk)) { failed = true; break; }
                        JitType uvs[JIT_MAX_UPVALS];
                        size_t n_uv = closure_extract_upvals(plan, callee, uvs);
                        int32_t sid = analyze_fn(plan, tchunk, &st.stack[callee_idx + 1], c_argc, uvs, n_uv);
                        if (sid < 0) { failed = true; break; }
                        if (plan->specs[sid]->return_type.kind == JIT_VOID) {
                            if (plan->specs[sid]->in_progress) {
                                sp->needs_reanalysis = true;
                                failed = true;
                            } else if (plan->specs[sid]->needs_reanalysis) {
                                needs_retry = true;
                                advance_fallthrough = false;
                            } else {
                                failed = true;
                            }
                            break;
                        }
                        JitType rty = plan->specs[sid]->return_type;
                        if (tchunk->is_async && !is_spawn_ret_ok(rty)) { failed = true; break; }
                        sp->resolved[pc].kind = tchunk->is_async ? JIT_RES_SPAWN : JIT_RES_DIRECT;
                        sp->resolved[pc].target_spec_id = sid;
                        st.stack_len = callee_idx;
                        st.stack_exact_int[st.stack_len] = false;
                        st.stack[st.stack_len++] = tchunk->is_async
                            ? (JitType){.kind = JIT_TASK, .elem_kind = rty.kind, .spec_id = -1, .env_template_id = -1}
                            : rty;
                        break;
                    }
                    case OP_CALL_BUILTIN: {
                        size_t c_argc = ins.a;
                        RushBuiltinId bid = (RushBuiltinId)ins.b;
                        if (st.stack_len < c_argc) { failed = true; break; }
                        size_t base = st.stack_len - c_argc;
                        JitType ret = jt_simple(JIT_VOID);
                        bool ok = true;

                        switch (bid) {
                            case BUILTIN_SIN:
                            case BUILTIN_COS:
                            case BUILTIN_SQRT:
                            case BUILTIN_ABS:
                            case BUILTIN_FLOOR:
                            case BUILTIN_CEIL:
                            case BUILTIN_ROUND:
                            case BUILTIN_DEG:
                            case BUILTIN_RAD:
                                ok = (c_argc == 1 && is_num(st.stack[base]));
                                ret = jt_simple(JIT_FLOAT);
                                break;
                            case BUILTIN_POW:
                            case BUILTIN_MIN:
                            case BUILTIN_MAX:
                                ok = (c_argc == 2 && is_num(st.stack[base]) && is_num(st.stack[base + 1]));
                                ret = jt_simple(JIT_FLOAT);
                                break;
                            case BUILTIN_CLAMP:
                                ok = (c_argc == 3 && is_num(st.stack[base]) && is_num(st.stack[base + 1]) && is_num(st.stack[base + 2]));
                                ret = jt_simple(JIT_FLOAT);
                                break;
                            case BUILTIN_LERP:
                                if (c_argc == 3 && is_num(st.stack[base]) && is_num(st.stack[base + 1]) && is_num(st.stack[base + 2])) {
                                    ret = jt_simple(JIT_FLOAT);
                                } else if (c_argc == 3 && is_vec(st.stack[base]) && st.stack[base].kind == st.stack[base + 1].kind && is_num(st.stack[base + 2])) {
                                    ret = st.stack[base];
                                } else ok = false;
                                break;
                            case BUILTIN_SMOOTHSTEP:
                                ok = (c_argc == 3 && is_num(st.stack[base]) && is_num(st.stack[base + 1]) && is_num(st.stack[base + 2]));
                                ret = jt_simple(JIT_FLOAT);
                                break;
                            case BUILTIN_VEC2:
                            case BUILTIN_VEC3:
                            case BUILTIN_VEC4: {
                                size_t dim = bid == BUILTIN_VEC2 ? 2 : bid == BUILTIN_VEC3 ? 3 : 4;
                                ok = (c_argc == dim);
                                for (size_t i = 0; i < c_argc && ok; i++) ok = is_num(st.stack[base + i]);
                                ret = jt_simple(dim == 2 ? JIT_VEC2 : dim == 3 ? JIT_VEC3 : JIT_VEC4);
                                break;
                            }
                            case BUILTIN_DOT:
                                ok = (c_argc == 2 && is_vec(st.stack[base]) && st.stack[base].kind == st.stack[base + 1].kind);
                                ret = jt_simple(JIT_FLOAT);
                                break;
                            case BUILTIN_CROSS:
                                ok = (c_argc == 2 && st.stack[base].kind == JIT_VEC3 && st.stack[base + 1].kind == JIT_VEC3);
                                ret = jt_simple(JIT_VEC3);
                                break;
                            case BUILTIN_LENGTH:
                                ok = (c_argc == 1 && is_vec(st.stack[base]));
                                ret = jt_simple(JIT_FLOAT);
                                break;
                            case BUILTIN_NORMALIZE:
                                ok = (c_argc == 1 && is_vec(st.stack[base]));
                                ret = st.stack[base];
                                break;
                            case BUILTIN_INT:
                                ok = (c_argc == 1 && is_num(st.stack[base]));
                                ret = jt_simple(JIT_INT);
                                break;
                            case BUILTIN_FLOAT:
                                ok = (c_argc == 1 && is_num(st.stack[base]));
                                ret = jt_simple(JIT_FLOAT);
                                break;
                            case BUILTIN_POPCNT:
                            case BUILTIN_CLZ:
                            case BUILTIN_CTZ:
                                ok = (c_argc == 1 && is_num(st.stack[base]));
                                ret = jt_simple(JIT_INT);
                                break;
                            case BUILTIN_RANGE_ITER:
                                ok = ((c_argc == 2 || c_argc == 3) && is_num(st.stack[base]) && is_num(st.stack[base + 1]) &&
                                      (c_argc == 2 || is_num(st.stack[base + 2])));
                                ret = jt_simple(JIT_RANGE);
                                break;
                            case BUILTIN_MAP:
                            case BUILTIN_FILTER: {
                                if (c_argc != 2) { ok = false; break; }
                                JitType seq = st.stack[base];
                                JitType cb = st.stack[base + 1];
                                if ((seq.kind != JIT_RANGE && seq.kind != JIT_PIPELINE) || cb.kind != JIT_CLOSURE) {
                                    ok = false;
                                    break;
                                }
                                JitType next = seq.kind == JIT_RANGE
                                    ? (JitType){.kind = JIT_PIPELINE, .elem_kind = JIT_FLOAT, .stage_count = 0}
                                    : seq;
                                if (next.stage_count >= JIT_MAX_STAGES) { ok = false; break; }
                                JitType elem_t = jt_simple(next.elem_kind);
                                int32_t c_sid = -1;
                                JitType c_ret;
                                /* Set cb upvals if any */
                                const RushChunk *cb_chunk = plan->bc->chunks[cb.aux_id];
                                JitType c_uvs[JIT_MAX_UPVALS];
                                size_t c_uvn = closure_extract_upvals(plan, cb, c_uvs);
                                c_sid = analyze_fn(plan, cb_chunk, &elem_t, 1, c_uvs, c_uvn);
                                if (c_sid < 0) { ok = false; break; }
                                c_ret = plan->specs[c_sid]->return_type;
                                if (bid == BUILTIN_FILTER) {
                                    if (c_ret.kind != JIT_BOOL) { ok = false; break; }
                                } else {
                                    if (!is_num(c_ret) && c_ret.kind != JIT_BOOL) { ok = false; break; }
                                    next.elem_kind = c_ret.kind;
                                }
                                next.stages[next.stage_count++] = (JitPipelineStage){
                                    .kind = bid == BUILTIN_MAP ? PIPE_STAGE_MAP : PIPE_STAGE_FILTER,
                                    .spec_id = c_sid,
                                    .closure_chunk_id = cb.aux_id,
                                };
                                ret = next;
                                break;
                            }
                            case BUILTIN_FOLD:
                            case BUILTIN_PAR_FOLD: {
                                if (c_argc != 3) { ok = false; break; }
                                JitType seq = st.stack[base];
                                JitType acc = st.stack[base + 1];
                                JitType cb = st.stack[base + 2];
                                if ((seq.kind != JIT_RANGE && seq.kind != JIT_PIPELINE) || cb.kind != JIT_CLOSURE) {
                                    ok = false;
                                    break;
                                }
                                if (bid == BUILTIN_PAR_FOLD) {
                                    for (uint8_t si = 0; si < seq.stage_count && ok; si++) {
                                        if (chunk_has_set_upval(plan->bc->chunks[seq.stages[si].closure_chunk_id])) ok = false;
                                    }
                                    if (!ok) break;
                                }
                                JitType elem_t = jt_simple(seq.kind == JIT_RANGE ? JIT_FLOAT : seq.elem_kind);
                                JitType f_args[2] = {acc, elem_t};
                                const RushChunk *cb_chunk = plan->bc->chunks[cb.aux_id];
                                if (bid == BUILTIN_PAR_FOLD && chunk_has_set_upval(cb_chunk)) { ok = false; break; }
                                JitType c_uvs[JIT_MAX_UPVALS];
                                size_t c_uvn = closure_extract_upvals(plan, cb, c_uvs);
                                int32_t f_sid = analyze_fn(plan, cb_chunk, f_args, 2, c_uvs, c_uvn);
                                if (f_sid < 0) { ok = false; break; }
                                JitType f_ret = plan->specs[f_sid]->return_type;
                                /* Re-specialize if acc promoted from Int -> Float on first iteration (e.g. fold(0, (s, x) => s + x) where x: float)! */
                                if (!rush_jit_types_equal(f_ret, acc)) {
                                    JitType f_args2[2] = {f_ret, elem_t};
                                    f_sid = analyze_fn(plan, cb_chunk, f_args2, 2, c_uvs, c_uvn);
                                    if (f_sid < 0) { ok = false; break; }
                                    f_ret = plan->specs[f_sid]->return_type;
                                }
                                if (bid == BUILTIN_PAR_FOLD && (f_ret.kind != JIT_INT && f_ret.kind != JIT_FLOAT && f_ret.kind != JIT_BOOL)) { ok = false; break; }
                                sp->resolved[pc].kind = (bid == BUILTIN_PAR_FOLD) ? JIT_RES_PAR_FOLD : JIT_RES_PIPELINE_FOLD;
                                sp->resolved[pc].fold_spec_id = f_sid;
                                sp->resolved[pc].pipeline_seq = seq;
                                sp->resolved[pc].acc_type = acc;
                                ret = f_ret;
                                break;
                            }
                            case BUILTIN_SUM:
                            case BUILTIN_PAR_SUM: {
                                if (c_argc != 1) { ok = false; break; }
                                JitType seq = st.stack[base];
                                if (seq.kind != JIT_RANGE && seq.kind != JIT_PIPELINE) { ok = false; break; }
                                if (bid == BUILTIN_PAR_SUM) {
                                    for (uint8_t si = 0; si < seq.stage_count && ok; si++) {
                                        if (chunk_has_set_upval(plan->bc->chunks[seq.stages[si].closure_chunk_id])) ok = false;
                                    }
                                    if (!ok) break;
                                }
                                JitType elem_t = jt_simple(seq.kind == JIT_RANGE ? JIT_FLOAT : seq.elem_kind);
                                if (!is_num(elem_t)) { ok = false; break; }
                                sp->resolved[pc].kind = (bid == BUILTIN_PAR_SUM) ? JIT_RES_PAR_SUM : JIT_RES_PIPELINE_SUM;
                                sp->resolved[pc].pipeline_seq = seq;
                                ret = elem_t;
                                break;
                            }
                            case BUILTIN_COUNT:
                            case BUILTIN_PAR_COUNT: {
                                if (c_argc != 1) { ok = false; break; }
                                JitType seq = st.stack[base];
                                if (seq.kind != JIT_RANGE && seq.kind != JIT_PIPELINE) { ok = false; break; }
                                if (bid == BUILTIN_PAR_COUNT) {
                                    for (uint8_t si = 0; si < seq.stage_count && ok; si++) {
                                        if (chunk_has_set_upval(plan->bc->chunks[seq.stages[si].closure_chunk_id])) ok = false;
                                    }
                                    if (!ok) break;
                                }
                                sp->resolved[pc].kind = (bid == BUILTIN_PAR_COUNT) ? JIT_RES_PAR_COUNT : JIT_RES_PIPELINE_COUNT;
                                sp->resolved[pc].pipeline_seq = seq;
                                ret = jt_simple(JIT_INT);
                                break;
                            }
                            case BUILTIN_NUM_THREADS:
                                ok = (c_argc == 0);
                                ret = jt_simple(JIT_INT);
                                break;
                            case BUILTIN_ARENA: {
                                if (c_argc != 4 || st.stack[base].kind != JIT_STR_CONST ||
                                    !is_num(st.stack[base + 1]) ||
                                    st.stack[base + 2].kind != JIT_BOOL ||
                                    st.stack[base + 3].kind != JIT_BOOL) {
                                    ok = false;
                                    break;
                                }
                                /* Read literal cap from preceding constant if possible? We expect `OP_CONST cap` at pc - 3! */
                                if (pc >= 3 && chunk->code[pc - 3].op == OP_CONST) {
                                    RushVal cv = chunk->constants[chunk->code[pc - 3].b];
                                    int64_t cap = 0;
                                    if (!rush_as_exact_i64(cv, &cap) || cap < 0) { ok = false; break; }
                                    ret = (JitType){.kind = JIT_ARENA, .arena_cap = (uint32_t)cap};
                                } else {
                                    ok = false;
                                }
                                break;
                            }
                            case BUILTIN_ARENA_RUN: {
                                if (c_argc != 2 || st.stack[base].kind != JIT_ARENA ||
                                    st.stack[base + 1].kind != JIT_CLOSURE) {
                                    ok = false;
                                    break;
                                }
                                JitType ar = st.stack[base];
                                JitType cb = st.stack[base + 1];
                                const RushChunk *cb_chunk = plan->bc->chunks[cb.aux_id];
                                JitType c_uvs[JIT_MAX_UPVALS];
                                size_t c_uvn = closure_extract_upvals(plan, cb, c_uvs);
                                int32_t sid = analyze_fn(plan, cb_chunk, NULL, 0, c_uvs, c_uvn);
                                if (sid < 0 || plan->specs[sid]->return_type.kind == JIT_VOID) {
                                    ok = false;
                                    break;
                                }
                                sp->resolved[pc].kind = JIT_RES_ARENA_RUN;
                                sp->resolved[pc].target_spec_id = sid;
                                sp->resolved[pc].arena_cap = ar.arena_cap;
                                sp->resolved[pc].arena_cost = cb_chunk->mut_local_count;
                                ret = plan->specs[sid]->return_type;
                                break;
                            }
                            default:
                                ok = false;
                                break;
                        }
                        if (!ok) { failed = true; break; }
                        if (sp->resolved[pc].kind == JIT_RES_NONE) {
                            sp->resolved[pc].kind = JIT_RES_BUILTIN;
                            sp->resolved[pc].builtin_id = bid;
                        }
                        st.stack_len = base;
                        st.stack_exact_int[st.stack_len] = false;
                        st.stack[st.stack_len++] = ret;
                        break;
                    }
                    case OP_AWAIT: {
                        if (st.stack_len == 0) { failed = true; break; }
                        JitType tt = st.stack[--st.stack_len];
                        if (tt.kind == JIT_TASK) {
                            sp->resolved[pc].kind = JIT_RES_AWAIT;
                            sp->resolved[pc].field_type = jt_simple(tt.elem_kind);
                            st.stack_exact_int[st.stack_len] = false;
                            st.stack[st.stack_len++] = jt_simple(tt.elem_kind);
                        } else {
                            sp->resolved[pc].kind = JIT_RES_NONE;
                            st.stack_exact_int[st.stack_len] = false;
                            st.stack[st.stack_len++] = tt;
                        }
                        break;
                    }
                    case OP_RETURN: {
                        if (st.stack_len == 0) { failed = true; break; }
                        JitType rt = st.stack[--st.stack_len];
                        if (sp->return_type.kind == JIT_VOID) {
                            sp->return_type = rt;
                        } else if (!rush_jit_types_equal(sp->return_type, rt)) {
                            /* Allow Int -> Float widening on return? Exact match required here */
                            failed = true;
                        }
                        advance_fallthrough = false;
                        break;
                    }
                    default:
                        failed = true;
                        break;
                }

                if (failed) break;
                if (branch_target < chunk->code_len) {
                    bool changed = false;
                    if (!merge_state(&sp->states[branch_target], &st, &changed)) { failed = true; break; }
                    if (changed && !in_queue[branch_target]) {
                        if (qt == q_cap) {
                            q_cap *= 2;
                            queue = realloc(queue, q_cap * sizeof(size_t));
                        }
                        queue[qt++] = branch_target;
                        in_queue[branch_target] = true;
                    }
                }
                if (!advance_fallthrough) break;
                pc++;
                if (pc < chunk->code_len && sp->block_starts[pc]) {
                    bool changed = false;
                    if (!merge_state(&sp->states[pc], &st, &changed)) { failed = true; break; }
                    if (changed && !in_queue[pc]) {
                        if (qt == q_cap) {
                            q_cap *= 2;
                            queue = realloc(queue, q_cap * sizeof(size_t));
                        }
                        queue[qt++] = pc;
                        in_queue[pc] = true;
                    }
                    break;
                }
            }
        }

        free(queue);
        free(in_queue);
        if (failed) {
            sp->in_progress = false;
            return sp->needs_reanalysis ? (int32_t)sp->spec_id : -1;
        }
        if (sp->return_type.kind == JIT_VOID) {
            if (needs_retry) continue;
            sp->in_progress = false;
            return -1;
        }
        if (!needs_retry) {
            /* FMA fusion scan on straight-line reachable instructions */
            for (size_t pc = 0; pc + 1 < chunk->code_len; pc++) {
                if (!sp->states[pc].reachable || !sp->states[pc + 1].reachable) continue;
                if (sp->block_starts[pc + 1]) continue;
                RushInstr i0 = chunk->code[pc];
                RushInstr i1 = chunk->code[pc + 1];
                if (i0.op == OP_MUL && (i1.op == OP_ADD || i1.op == OP_SUB)) {
                    /* Verify stack[top] is Float result from OP_MUL and stack[top-1] at pc+1 is Float */
                    if (sp->states[pc + 1].stack_len >= 2 &&
                        sp->states[pc + 1].stack[sp->states[pc + 1].stack_len - 1].kind == JIT_FLOAT &&
                        sp->states[pc + 1].stack[sp->states[pc + 1].stack_len - 2].kind == JIT_FLOAT) {
                        if (i1.op == OP_ADD) sp->resolved[pc].fuse_fmadd_next = true;
                        else sp->resolved[pc].fuse_fmsub_next = true;
                        sp->resolved[pc + 1].fused_skip = true;
                    }
                }
            }
            sp->in_progress = false;
            return (int32_t)sp->spec_id;
        }
    }
    sp->in_progress = false;
    return -1;
}

JitProgramPlan *rush_jit_analyze(const RushBytecodeProgram *bc) {
    JitProgramPlan *plan = calloc(1, sizeof(JitProgramPlan));
    plan->bc = bc;
    plan->struct_count = bc->struct_count;
    if (plan->struct_count > 0) {
        plan->structs = calloc(plan->struct_count, sizeof(JitStructLayout));
        for (size_t i = 0; i < plan->struct_count; i++) {
            plan->structs[i].desc = &bc->structs[i];
        }
    }
    plan->main_spec_id = analyze_fn(plan, bc->main_chunk, NULL, 0, NULL, 0);
    if (plan->main_spec_id < 0) {
        rush_jit_plan_free(plan);
        return NULL;
    }
    return plan;
}

void rush_jit_plan_free(JitProgramPlan *plan) {
    if (!plan) return;
    for (size_t i = 0; i < plan->spec_count; i++) {
        JitFuncSpec *sp = plan->specs[i];
        free(sp->block_starts);
        free(sp->states);
        free(sp->resolved);
        free(sp);
    }
    free(plan->specs);
    free(plan->closure_templates);
    free(plan->structs);
    free(plan);
}

uint64_t *rush_jit_alloc_cells(JitCtx *ctx, size_t count) {
    if (ctx->upval_bump + count <= ctx->upval_cap) {
        uint64_t *ptr = ctx->upval_cells + ctx->upval_bump;
        ctx->upval_bump += count;
        return ptr;
    }
    size_t cap = count > 256 ? count : 256;
    size_t bytes = cap * sizeof(uint64_t);
    if (ctx->extra_bytes_used + bytes > ctx->max_heap_bytes) {
        ctx->error_code = JIT_ERR_OOM;
        return ctx->inline_cells;
    }
    uint64_t *cells = calloc(cap, sizeof(uint64_t));
    if (!cells) {
        ctx->error_code = JIT_ERR_OOM;
        return ctx->inline_cells;
    }
    JitCellChunk *ch = malloc(sizeof(JitCellChunk));
    ch->cells = cells;
    ch->next = ctx->overflow_chunks;
    ctx->overflow_chunks = ch;
    ctx->extra_bytes_used += bytes;
    ctx->upval_cells = cells;
    ctx->upval_cap = cap;
    ctx->upval_bump = count;
    return cells;
}

void rush_jit_range_check(JitCtx *ctx, double start, double end, double step, uint32_t s, uint32_t e) {
    if (!isfinite(start) || !isfinite(end) || !isfinite(step) || step == 0.0 ||
        (step > 0.0 && start < end && start + step == start) ||
        (step < 0.0 && start > end && start + step == start)) {
        ctx->error_code = JIT_ERR_RANGE_STAGNANT;
        ctx->err_start = s;
        ctx->err_end = e;
    }
}

int64_t rush_jit_coerce_f64_to_i64(JitCtx *ctx, double d, uint32_t s, uint32_t e) {
    if (!isfinite(d) || trunc(d) != d || d < -9223372036854775808.0 || d >= 9223372036854775808.0) {
        ctx->error_code = JIT_ERR_TYPE_COERCE;
        ctx->err_start = s;
        ctx->err_end = e;
        return 0;
    }
    return (int64_t)d;
}

double rush_jit_fmod(double a, double b) {
    return rush_exact_remainder(a, b);
}

int rush_jit_int_f64_eq_helper(int64_t a, double b) {
    return rush_int_f64_eq(a, b) ? 1 : 0;
}

int rush_jit_int_f64_cmp_helper(int64_t a, double b) {
    return rush_int_f64_cmp(a, b);
}

typedef struct RushJitTaskNode {
    alignas(64) _Atomic uint32_t state; /* 0 = pending, 1 = done, 2 = err */
    _Atomic bool claimed;
    uint32_t spec_id;
    uint32_t ret_kind;
    uint32_t error_code;
    uint32_t err_start;
    uint32_t err_end;
    struct RushJitTaskNode *next_cleanup;
    void *env_ptr;
    uint64_t *arg_slots;
    size_t slot_count;
    uint64_t inline_slots[16];
    RushTaskGroup *group;
    const RushJitModule *jit_mod;
    const volatile uint8_t *cancel_ptr;
    int64_t budget_steps;
    int64_t budget_depth;
    uint64_t ret_val;
    double out_vec[4];
} RushJitTaskNode;

static void jit_task_run_body(RushJitTaskNode *t) {
    RushTaskGroup *grp = t->group;

    if (rush_group_is_cancelled(grp) ||
        (t->cancel_ptr && atomic_load_explicit((const _Atomic uint8_t *)t->cancel_ptr, memory_order_acquire))) {
        t->error_code = JIT_ERR_CANCEL;
        atomic_store_explicit(&t->state, 2u, memory_order_release);
        return;
    }

    JitCtx child = {0};
    child.steps_rem = t->budget_steps > 0 ? t->budget_steps : 1000000LL;
    child.depth_rem = t->budget_depth > 0 ? t->budget_depth : 512LL;
    child.cancel_ptr = t->cancel_ptr ? t->cancel_ptr : (const volatile uint8_t *)&grp->cancelled;
    child.upval_cells = child.inline_cells;
    child.upval_bump = 0;
    child.upval_cap = 256;
    child.max_heap_bytes = 64u * 1024u * 1024u;
    child.task_group = grp;
    child.jit_mod = t->jit_mod;

    RushJitSpawnThunkFn thunk = (RushJitSpawnThunkFn)t->jit_mod->spawn_thunks[t->spec_id];
    uint64_t rval = 0;
    thunk(&child, t->env_ptr, t->arg_slots, &rval);

    JitCellChunk *ch = child.overflow_chunks;
    while (ch) {
        JitCellChunk *nxt = ch->next;
        free(ch->cells);
        free(ch);
        ch = nxt;
    }

    if (child.error_code != JIT_ERR_NONE) {
        t->error_code = child.error_code;
        t->err_start = child.err_start;
        t->err_end = child.err_end;
        atomic_store_explicit(&t->state, 2u, memory_order_release);
    } else {
        t->ret_val = rval;
        memcpy(t->out_vec, child.out_vec, sizeof(t->out_vec));
        atomic_store_explicit(&t->state, 1u, memory_order_release);
    }
}

static void jit_task_worker(void *arg) {
    RushJitTaskNode *t = (RushJitTaskNode *)arg;
    RushTaskGroup *grp = t->group;
    if (!atomic_exchange_explicit(&t->claimed, true, memory_order_acq_rel)) {
        jit_task_run_body(t);
    }
    rush_group_task_end(grp);
}

void *rush_jit_spawn(
    JitCtx *ctx,
    uint32_t spec_id,
    void *env_ptr,
    const uint64_t *arg_slots,
    size_t slot_count,
    uint32_t ret_kind
) {
    RushTaskGroup *grp = (RushTaskGroup *)ctx->task_group;
    RushJitTaskNode *t = aligned_alloc(64, ((sizeof(RushJitTaskNode) + 63u) / 64u) * 64u);
    memset(t, 0, sizeof(*t));
    atomic_init(&t->state, 0u);
    atomic_init(&t->claimed, false);
    t->spec_id = spec_id;
    t->ret_kind = ret_kind;
    t->env_ptr = env_ptr;
    t->slot_count = slot_count;
    if (slot_count <= 16u) {
        t->arg_slots = t->inline_slots;
    } else {
        t->arg_slots = malloc(slot_count * sizeof(uint64_t));
    }
    if (slot_count > 0 && arg_slots) {
        memcpy(t->arg_slots, arg_slots, slot_count * sizeof(uint64_t));
    }
    t->group = grp;
    t->jit_mod = ctx->jit_mod;
    t->cancel_ptr = ctx->cancel_ptr;
    t->budget_steps = ctx->steps_rem > 0 ? ctx->steps_rem : 1000000LL;
    t->budget_depth = ctx->depth_rem > 0 ? ctx->depth_rem : 512LL;

    /* Register on lock-free cleanup list owned by root_group before submitting */
    RushJitTaskNode *head = (RushJitTaskNode *)atomic_load_explicit(&grp->jit_cleanup_head, memory_order_relaxed);
    do {
        t->next_cleanup = head;
    } while (!atomic_compare_exchange_weak_explicit(
                 &grp->jit_cleanup_head, (void **)&head, t,
                 memory_order_release, memory_order_relaxed));

    rush_group_task_begin(grp);
    rush_pool_submit(jit_task_worker, t);
    return t;
}

void rush_jit_await(JitCtx *ctx, void *task_ptr, uint64_t *out_ret) {
    RushJitTaskNode *t = (RushJitTaskNode *)task_ptr;
    uint32_t spin = 0;
    for (;;) {
        uint32_t st = atomic_load_explicit(&t->state, memory_order_acquire);
        if (st != 0u) {
            if (st == 2u) {
                ctx->error_code = t->error_code;
                ctx->err_start = t->err_start;
                ctx->err_end = t->err_end;
                *out_ret = 0;
                return;
            }
            *out_ret = t->ret_val;
            if (t->ret_kind == JIT_VEC2 || t->ret_kind == JIT_VEC3 || t->ret_kind == JIT_VEC4) {
                memcpy(ctx->out_vec, t->out_vec, sizeof(ctx->out_vec));
            }
            return;
        }
        if ((ctx->cancel_ptr && atomic_load_explicit((const _Atomic uint8_t *)ctx->cancel_ptr, memory_order_acquire)) ||
            (ctx->task_group && rush_group_is_cancelled((const RushTaskGroup *)ctx->task_group))) {
            ctx->error_code = JIT_ERR_CANCEL;
            *out_ret = 0;
            return;
        }
        if (!atomic_exchange_explicit(&t->claimed, true, memory_order_acq_rel)) {
            jit_task_run_body(t);
            continue;
        }
        rush_cpu_relax();
        if ((++spin & 63u) == 0u) sched_yield();
    }
}

typedef struct JitParChunkJob {
    RushJitParChunkFn fn;
    RushTaskGroup *group;
    const RushJitModule *jit_mod;
    const volatile uint8_t *cancel_ptr;
    const uint64_t *stage_envs;
    double start;
    double end;
    double step;
    uint64_t acc;
    int64_t steps_budget;
    int64_t steps_used;
    uint32_t error_code;
    uint32_t err_start;
    uint32_t err_end;
    _Atomic uint32_t *done_count;
} JitParChunkJob;

static void jit_par_chunk_run(JitParChunkJob *j) {
    JitCtx wctx = {0};
    wctx.steps_rem = j->steps_budget;
    wctx.depth_rem = 256;
    wctx.cancel_ptr = j->cancel_ptr;
    wctx.upval_cells = wctx.inline_cells;
    wctx.upval_bump = 0;
    wctx.upval_cap = 256;
    wctx.max_heap_bytes = 64u * 1024u * 1024u;
    wctx.task_group = j->group;
    wctx.jit_mod = j->jit_mod;

    j->fn(&wctx, j->stage_envs, j->start, j->end, j->step, &j->acc);
    j->steps_used = j->steps_budget - wctx.steps_rem;
    j->error_code = wctx.error_code;
    j->err_start = wctx.err_start;
    j->err_end = wctx.err_end;

    JitCellChunk *ch = wctx.overflow_chunks;
    while (ch) {
        JitCellChunk *nxt = ch->next;
        free(ch->cells);
        free(ch);
        ch = nxt;
    }
}

static void jit_par_chunk_worker(void *arg) {
    JitParChunkJob *j = (JitParChunkJob *)arg;
    jit_par_chunk_run(j);
    rush_group_task_end(j->group);
    atomic_fetch_add_explicit(j->done_count, 1u, memory_order_release);
}

uint64_t rush_jit_par_pipe_exec(JitCtx *ctx, const RushJitParCall *call) {
    rush_jit_range_check(ctx, call->start, call->end, call->step, call->sp_s, call->sp_e);
    if (ctx->error_code != JIT_ERR_NONE) return 0;

    bool fwd = call->step > 0.0;
    if (fwd ? (call->start >= call->end) : (call->start <= call->end)) {
        return (call->kind == 2u) ? call->init_acc : 0u;
    }

    double n_d = ceil((call->end - call->start) / call->step);
    size_t total = (!isfinite(n_d) || n_d < 0.0) ? 0u : (size_t)n_d;
    while (total > 0u) {
        double last = call->start + (double)(total - 1u) * call->step;
        if (fwd ? (last < call->end) : (last > call->end)) break;
        total--;
    }
    if (total == 0u) {
        return (call->kind == 2u) ? call->init_acc : 0u;
    }

    const RushJitModule *mod = ctx->jit_mod;
    RushJitParChunkFn kfn = (RushJitParChunkFn)mod->par_kernels[call->kernel_id];

    uint32_t nt = rush_runtime_num_threads();
    size_t n_chunks = (size_t)nt * 4u;
    if (total < 256u) n_chunks = 1u;
    else if (n_chunks > total) n_chunks = total;
    if (n_chunks > 64u) n_chunks = 64u;

    if (n_chunks == 1u) {
        uint64_t acc = (call->kind == 2u) ? call->init_acc : 0u;
        kfn(ctx, call->stage_envs, call->start, call->end, call->step, &acc);
        return acc;
    }

    RushTaskGroup *grp = (RushTaskGroup *)ctx->task_group;
    JitParChunkJob jobs[64];
    memset(jobs, 0, n_chunks * sizeof(JitParChunkJob));
    _Atomic uint32_t done = 0;

    size_t base_sz = total / n_chunks;
    size_t rem = total % n_chunks;
    size_t cur = 0;
    int64_t per_budget = ctx->steps_rem > 0 ? ctx->steps_rem : 1000000LL;
    for (size_t c = 0; c < n_chunks; c++) {
        size_t len = base_sz + (c < rem ? 1u : 0u);
        size_t idx0 = cur;
        size_t idx1 = cur + len;
        cur = idx1;
        jobs[c].fn = kfn;
        jobs[c].group = grp;
        jobs[c].jit_mod = mod;
        jobs[c].cancel_ptr = ctx->cancel_ptr;
        jobs[c].stage_envs = call->stage_envs;
        jobs[c].start = (c == 0u) ? call->start : (call->start + (double)idx0 * call->step);
        jobs[c].end = (c + 1u == n_chunks) ? call->end : (call->start + ((double)idx1 - 0.5) * call->step);
        jobs[c].step = call->step;
        jobs[c].acc = (call->kind == 2u) ? call->init_acc : 0u;
        jobs[c].steps_budget = per_budget;
        jobs[c].done_count = &done;
        if (c > 0) {
            rush_group_task_begin(grp);
            rush_pool_submit(jit_par_chunk_worker, &jobs[c]);
        }
    }

    jit_par_chunk_run(&jobs[0]);

    uint32_t spin = 0;
    while (atomic_load_explicit(&done, memory_order_acquire) < (uint32_t)(n_chunks - 1u)) {
        rush_cpu_relax();
        if ((++spin & 63u) == 0u) sched_yield();
    }

    for (size_t c = 0; c < n_chunks; c++) {
        if (jobs[c].error_code != JIT_ERR_NONE) {
            ctx->error_code = jobs[c].error_code;
            ctx->err_start = jobs[c].err_start;
            ctx->err_end = jobs[c].err_end;
            return 0;
        }
        ctx->steps_rem -= jobs[c].steps_used;
        if (ctx->steps_rem < 0) {
            ctx->error_code = JIT_ERR_FUEL;
            ctx->err_start = call->sp_s;
            ctx->err_end = call->sp_e;
            return 0;
        }
    }

    if (call->kind == 1u) {
        int64_t cnt = 0;
        for (size_t c = 0; c < n_chunks; c++) cnt += (int64_t)jobs[c].acc;
        return (uint64_t)cnt;
    }
    if (call->kind == 0u) {
        if (call->acc_is_float) {
            double sf = 0.0;
            for (size_t c = 0; c < n_chunks; c++) {
                double d = 0.0;
                memcpy(&d, &jobs[c].acc, sizeof(double));
                sf += d;
            }
            uint64_t out_b = 0;
            memcpy(&out_b, &sf, sizeof(double));
            return out_b;
        }
        int64_t si = 0;
        for (size_t c = 0; c < n_chunks; c++) si += (int64_t)jobs[c].acc;
        return (uint64_t)si;
    }
    /* PAR_FOLD combine in chunk order */
    RushJitCombineFn cfn = (RushJitCombineFn)mod->par_kernels[call->combine_id];
    uint64_t acc = jobs[0].acc;
    for (size_t c = 1; c < n_chunks; c++) {
        uint64_t nxt = 0;
        cfn(ctx, call->fold_env, acc, jobs[c].acc, &nxt);
        if (ctx->error_code != JIT_ERR_NONE) return 0;
        acc = nxt;
    }
    return acc;
}

int64_t rush_jit_num_threads(void) {
    return (int64_t)rush_runtime_num_threads();
}

static const char *jit_err_message(JitErrCode code) {
    switch (code) {
        case JIT_ERR_FUEL: return "Step budget exceeded";
        case JIT_ERR_CANCEL: return "Execution cancelled";
        case JIT_ERR_STACK_OVERFLOW: return "Call stack overflow";
        case JIT_ERR_DIV_ZERO: return "Division by zero";
        case JIT_ERR_INT_OVERFLOW: return "Integer overflow";
        case JIT_ERR_NON_FINITE_VEC: return "Non-finite vector result";
        case JIT_ERR_RANGE_STAGNANT: return "Range cannot advance finitely";
        case JIT_ERR_REGION_BUDGET: return "Region cell budget exceeded";
        case JIT_ERR_TYPE_COERCE: return "Binding value does not match its type annotation";
        case JIT_ERR_SQRT_NEG: return "sqrt requires non-negative number";
        case JIT_ERR_OOM: return "Memory limit exceeded";
        default: return "JIT execution error";
    }
}

RushResult rush_jit_execute(RushJitModule *mod, RushLimits limits) {
    static const _Atomic uint8_t never_cancelled = 0;
    RushTaskGroup root_group;
    rush_group_init(&root_group, limits.cancel_flag);

    JitCtx ctx = {0};
    ctx.steps_rem = (int64_t)(limits.max_steps ? limits.max_steps : 1000000ULL);
    ctx.depth_rem = (int64_t)(limits.max_depth ? limits.max_depth : 512u);
    ctx.cancel_ptr = limits.cancel_flag ? (const volatile uint8_t *)limits.cancel_flag
                                        : (const volatile uint8_t *)&never_cancelled;
    ctx.upval_cells = ctx.inline_cells;
    ctx.upval_bump = 0;
    ctx.upval_cap = 256;
    ctx.max_heap_bytes = limits.max_heap_bytes ? limits.max_heap_bytes : (64u * 1024u * 1024u);
    ctx.task_group = &root_group;
    ctx.jit_mod = mod;

    uint64_t raw_ret = 0;
    mod->entry_fn(&ctx, NULL, &raw_ret);

    rush_group_cancel(&root_group);
    rush_group_drain(&root_group);
    {
        RushJitTaskNode *cur_t = (RushJitTaskNode *)atomic_load_explicit(&root_group.jit_cleanup_head, memory_order_acquire);
        while (cur_t) {
            RushJitTaskNode *nxt = cur_t->next_cleanup;
            if (cur_t->arg_slots && cur_t->arg_slots != cur_t->inline_slots) free(cur_t->arg_slots);
            free(cur_t);
            cur_t = nxt;
        }
    }

    JitCellChunk *ch = ctx.overflow_chunks;
    while (ch) {
        JitCellChunk *next = ch->next;
        free(ch->cells);
        free(ch);
        ch = next;
    }

    if (ctx.error_code != JIT_ERR_NONE) {
        return (RushResult){
            .ok = false,
            .span_start = ctx.err_start,
            .span_end = ctx.err_end,
            .error = strdup(jit_err_message((JitErrCode)ctx.error_code)),
        };
    }

    JitType rt = mod->plan->specs[mod->plan->main_spec_id]->return_type;
    RushResult r = {.ok = true};
    char buf[160];
    switch (rt.kind) {
        case JIT_NULL:
            r.kind = RUSH_KIND_NULL;
            r.formatted = strdup("null");
            break;
        case JIT_BOOL:
            r.kind = RUSH_KIND_BOOL;
            r.as_bool = (raw_ret & 0xFFu) != 0;
            r.formatted = strdup(r.as_bool ? "true" : "false");
            break;
        case JIT_INT:
            r.kind = RUSH_KIND_INT;
            r.as_int = (int64_t)raw_ret;
            r.as_float = (double)r.as_int;
            snprintf(buf, sizeof(buf), "%lld", (long long)r.as_int);
            r.formatted = strdup(buf);
            break;
        case JIT_FLOAT: {
            r.kind = RUSH_KIND_FLOAT;
            memcpy(&r.as_float, &raw_ret, sizeof(double));
            if (r.as_float == 0.0) r.as_float = 0.0;
            snprintf(buf, sizeof(buf), "%.15g", r.as_float);
            r.formatted = strdup(buf);
            break;
        }
        case JIT_VEC2:
            r.kind = RUSH_KIND_VEC2;
            memcpy(r.vec, ctx.out_vec, sizeof(r.vec));
            snprintf(buf, sizeof(buf), "vec2(%.15g, %.15g)", r.vec[0], r.vec[1]);
            r.formatted = strdup(buf);
            break;
        case JIT_VEC3:
            r.kind = RUSH_KIND_VEC3;
            memcpy(r.vec, ctx.out_vec, sizeof(r.vec));
            snprintf(buf, sizeof(buf), "vec3(%.15g, %.15g, %.15g)", r.vec[0], r.vec[1], r.vec[2]);
            r.formatted = strdup(buf);
            break;
        case JIT_VEC4:
            r.kind = RUSH_KIND_VEC4;
            memcpy(r.vec, ctx.out_vec, sizeof(r.vec));
            snprintf(buf, sizeof(buf), "vec4(%.15g, %.15g, %.15g, %.15g)", r.vec[0], r.vec[1], r.vec[2], r.vec[3]);
            r.formatted = strdup(buf);
            break;
        default:
            r.kind = RUSH_KIND_OTHER;
            r.formatted = strdup("<jit>");
            break;
    }
    return r;
}
