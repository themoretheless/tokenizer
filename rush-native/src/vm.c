#include "vm.h"

#include <ctype.h>
#include <math.h>
#include <sched.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static const double K_PI = 3.14159265358979323846;

struct RushVmTask {
    alignas(64) _Atomic uint32_t refs;
    alignas(64) _Atomic uint32_t state; /* 0 = pending, 1 = done, 2 = err */
    _Atomic bool claimed;
    _Atomic bool cancel_flag;
    RushTaskGroup *group;
    RushBytecodeProgram *prog;
    RushLimits limits;
    RushHeap arg_heap;
    RushVal closure_val;
    RushVal *args;
    size_t argc;
    RushHeap res_heap;
    RushVal res_val;
    char error_msg[256];
    uint32_t err_start;
    uint32_t err_end;
};

void rush_vm_task_retain(RushVmTask *t) {
    if (!t) return;
    atomic_fetch_add_explicit(&t->refs, 1u, memory_order_relaxed);
}

void rush_vm_task_release(RushVmTask *t) {
    if (!t) return;
    if (atomic_fetch_sub_explicit(&t->refs, 1u, memory_order_acq_rel) != 1u) {
        return;
    }
    rush_heap_destroy(&t->arg_heap);
    free(t->args);
    rush_heap_destroy(&t->res_heap);
    free(t);
}

static bool vm_should_cancel(const RushVm *vm) {
    if (vm->limits.cancel_flag &&
        atomic_load_explicit(vm->limits.cancel_flag, memory_order_acquire)) {
        return true;
    }
    if (vm->group && rush_group_is_cancelled(vm->group)) {
        return true;
    }
    return false;
}

bool rush_vm_err(RushVm *vm, uint32_t s, uint32_t e, const char *msg) {
    if (!vm->has_error) {
        vm->has_error = true;
        snprintf(vm->error_msg, sizeof(vm->error_msg), "%s", msg);
        vm->err_start = s;
        vm->err_end = e;
    }
    return false;
}

static bool vm_check_oom(RushVm *vm, bool oom, uint32_t s, uint32_t e) {
    if (RUSH_UNLIKELY(oom)) {
        return rush_vm_err(vm, s, e, "Memory limit exceeded");
    }
    return true;
}

static inline bool vm_push(RushVm *vm, RushVal v) {
    if (RUSH_UNLIKELY(vm->stack_len >= vm->stack_cap)) {
        size_t next = vm->stack_cap ? vm->stack_cap * 2 : 1024;
        vm->stack = realloc(vm->stack, next * sizeof(RushVal));
        vm->stack_cap = next;
    }
    vm->stack[vm->stack_len++] = v;
    return true;
}

static inline RushVal vm_pop(RushVm *vm) {
    return vm->stack[--vm->stack_len];
}

static inline RushVal vm_peek(const RushVm *vm, size_t dist) {
    return vm->stack[vm->stack_len - 1 - dist];
}

static bool swizzle_lane(char c, bool *is_color, int *lane) {
    switch (c) {
        case 'x': *is_color = false; *lane = 0; return true;
        case 'y': *is_color = false; *lane = 1; return true;
        case 'z': *is_color = false; *lane = 2; return true;
        case 'w': *is_color = false; *lane = 3; return true;
        case 'r': *is_color = true; *lane = 0; return true;
        case 'g': *is_color = true; *lane = 1; return true;
        case 'b': *is_color = true; *lane = 2; return true;
        case 'a': *is_color = true; *lane = 3; return true;
        default: return false;
    }
}

static bool get_swizzle(RushVm *vm, RushVec vec, const char *name, RushVal *out, uint32_t s, uint32_t e) {
    size_t len = strlen(name);
    if (len == 0 || len > 4) return rush_vm_err(vm, s, e, "Invalid vector swizzle");
    bool color0 = false;
    double vals[4];
    for (size_t i = 0; i < len; i++) {
        bool is_col = false;
        int lane = 0;
        if (!swizzle_lane(name[i], &is_col, &lane) || (i > 0 && is_col != color0) || (uint32_t)lane >= vec.dim) {
            return rush_vm_err(vm, s, e, "Invalid vector swizzle");
        }
        if (i == 0) color0 = is_col;
        vals[i] = vec.v[lane];
    }
    if (len == 1) {
        *out = rush_val_float(vals[0]);
        return true;
    }
    bool oom = false;
    RushVec rv = len == 2 ? rush_vec2(vals[0], vals[1])
               : len == 3 ? rush_vec3(vals[0], vals[1], vals[2])
                          : rush_vec4(vals[0], vals[1], vals[2], vals[3]);
    *out = rush_make_vec(&vm->heap, rv, &oom);
    return vm_check_oom(vm, oom, s, e);
}

static bool set_swizzle(RushVm *vm, RushObjVec *ov, const char *name, RushVal val, uint32_t s, uint32_t e) {
    size_t len = strlen(name);
    if (len == 0 || len > 4) return rush_vm_err(vm, s, e, "Invalid swizzle assignment");
    bool color0 = false;
    int lanes[4];
    unsigned seen = 0;
    for (size_t i = 0; i < len; i++) {
        bool is_col = false;
        int lane = 0;
        if (!swizzle_lane(name[i], &is_col, &lane) || (i > 0 && is_col != color0) || (uint32_t)lane >= ov->vec.dim) {
            return rush_vm_err(vm, s, e, "Invalid swizzle assignment");
        }
        if (i == 0) color0 = is_col;
        if (seen & (1u << lane)) {
            return rush_vm_err(vm, s, e, "Duplicate lane in swizzle assignment");
        }
        seen |= (1u << lane);
        lanes[i] = lane;
    }
    if (len == 1) {
        double d;
        if (!rush_read_number(val, &d) || !isfinite(d)) {
            return rush_vm_err(vm, s, e, "Swizzle scalar component must be finite number");
        }
        ov->vec.v[lanes[0]] = d;
        return true;
    }
    if (!rush_is_obj_kind(val, OBJ_VEC)) {
        return rush_vm_err(vm, s, e, "Vector swizzle assignment requires matching vector");
    }
    RushVec rv = ((RushObjVec *)rush_as_obj(val))->vec;
    if (rv.dim != len || !rush_vec_is_finite(rv)) {
        return rush_vm_err(vm, s, e, "Vector swizzle dimension mismatch");
    }
    for (size_t i = 0; i < len; i++) {
        ov->vec.v[lanes[i]] = rv.v[i];
    }
    return true;
}

static bool check_range_bounds(RushVm *vm, double start, double end, double step, bool *out_forward, uint32_t s, uint32_t e) {
    if (!isfinite(start) || !isfinite(end) || !isfinite(step) || step == 0.0) {
        return rush_vm_err(vm, s, e, "Range cannot advance finitely");
    }
    bool forward = step > 0.0;
    if ((forward && start < end && start + step == start) ||
        (!forward && start > end && start + step == start)) {
        return rush_vm_err(vm, s, e, "Range cannot advance finitely");
    }
    *out_forward = forward;
    return true;
}

static bool match_pat_rec(const RushCompiledPat *pat, RushVal v, bool do_bind, RushVmCallFrame *fr, bool *out_ok) {
    switch (pat->kind) {
        case PAT_WILDCARD:
            *out_ok = true;
            return true;
        case PAT_BIND:
            if (do_bind && pat->bind_slot >= 0) {
                uint16_t slot = (uint16_t)pat->bind_slot;
                if (fr->cells && slot < fr->cell_count && fr->cells[slot]) {
                    fr->cells[slot]->value = v;
                }
            }
            *out_ok = true;
            return true;
        case PAT_NULL:
            *out_ok = rush_is_null(v);
            return true;
        case PAT_BOOL:
            *out_ok = rush_is_bool(v) && (rush_as_bool(v) == pat->bool_val);
            return true;
        case PAT_INT:
            *out_ok = rush_is_int(v) && (rush_as_int(v) == pat->int_val);
            return true;
        case PAT_FLOAT: {
            double d;
            *out_ok = rush_read_number(v, &d) && d == pat->float_val;
            return true;
        }
        case PAT_STR: {
            if (!rush_is_obj_kind(v, OBJ_STR)) { *out_ok = false; return true; }
            RushObjStr *st = (RushObjStr *)rush_as_obj(v);
            *out_ok = (st->len == pat->str_len && memcmp(st->data, pat->text, pat->str_len) == 0);
            return true;
        }
        case PAT_TUPLE: {
            if (!rush_is_obj_kind(v, OBJ_TUPLE)) { *out_ok = false; return true; }
            RushObjTuple *tp = (RushObjTuple *)rush_as_obj(v);
            if (tp->len != pat->item_count) { *out_ok = false; return true; }
            for (size_t i = 0; i < pat->item_count; i++) {
                bool sub = false;
                match_pat_rec(pat->items[i], tp->items[i], do_bind, fr, &sub);
                if (!sub) { *out_ok = false; return true; }
            }
            *out_ok = true;
            return true;
        }
        case PAT_VARIANT: {
            if (!rush_is_obj_kind(v, OBJ_VARIANT)) { *out_ok = false; return true; }
            RushObjVariant *vr = (RushObjVariant *)rush_as_obj(v);
            if (strcmp(vr->tag, pat->text) != 0 || vr->len != pat->item_count) {
                *out_ok = false;
                return true;
            }
            for (size_t i = 0; i < pat->item_count; i++) {
                bool sub = false;
                match_pat_rec(pat->items[i], vr->items[i], do_bind, fr, &sub);
                if (!sub) { *out_ok = false; return true; }
            }
            *out_ok = true;
            return true;
        }
        case PAT_RECORD: {
            if (rush_is_obj_kind(v, OBJ_RECORD)) {
                RushObjRecord *rc = (RushObjRecord *)rush_as_obj(v);
                for (size_t i = 0; i < pat->field_count; i++) {
                    RushVal fv = RUSH_VAL_NULL;
                    if (!rush_record_get(rc, pat->field_keys[i], &fv)) { *out_ok = false; return true; }
                    bool sub = false;
                    match_pat_rec(pat->field_pats[i], fv, do_bind, fr, &sub);
                    if (!sub) { *out_ok = false; return true; }
                }
                *out_ok = true;
                return true;
            }
            if (rush_is_obj_kind(v, OBJ_STRUCT)) {
                RushObjStruct *st = (RushObjStruct *)rush_as_obj(v);
                for (size_t i = 0; i < pat->field_count; i++) {
                    bool found = false;
                    RushVal fv = RUSH_VAL_NULL;
                    for (size_t j = 0; j < st->len; j++) {
                        if (strcmp(st->fields[j], pat->field_keys[i]) == 0) {
                            found = true;
                            fv = st->values[j];
                            break;
                        }
                    }
                    if (!found) { *out_ok = false; return true; }
                    bool sub = false;
                    match_pat_rec(pat->field_pats[i], fv, do_bind, fr, &sub);
                    if (!sub) { *out_ok = false; return true; }
                }
                *out_ok = true;
                return true;
            }
            *out_ok = false;
            return true;
        }
    }
    *out_ok = false;
    return true;
}

static bool bind_pat_with_vm(RushVm *vm, RushVmCallFrame *fr, const RushCompiledPat *pat, RushVal v, uint32_t s, uint32_t e) {
    switch (pat->kind) {
        case PAT_WILDCARD:
            return true;
        case PAT_BIND:
            if (pat->bind_slot >= 0) {
                uint16_t slot = (uint16_t)pat->bind_slot;
                if (fr->cells && slot < fr->cell_count && fr->cells[slot]) {
                    fr->cells[slot]->value = v;
                } else {
                    vm->stack[fr->stack_base + slot] = v;
                }
            }
            return true;
        case PAT_TUPLE: {
            if (!rush_is_obj_kind(v, OBJ_TUPLE)) return rush_vm_err(vm, s, e, "Tuple pattern mismatch");
            RushObjTuple *tp = (RushObjTuple *)rush_as_obj(v);
            if (tp->len != pat->item_count) return rush_vm_err(vm, s, e, "Tuple length mismatch");
            for (size_t i = 0; i < pat->item_count; i++) {
                if (!bind_pat_with_vm(vm, fr, pat->items[i], tp->items[i], s, e)) return false;
            }
            return true;
        }
        case PAT_VARIANT: {
            if (!rush_is_obj_kind(v, OBJ_VARIANT)) return rush_vm_err(vm, s, e, "Variant pattern mismatch");
            RushObjVariant *vr = (RushObjVariant *)rush_as_obj(v);
            if (strcmp(vr->tag, pat->text) != 0 || vr->len != pat->item_count) {
                return rush_vm_err(vm, s, e, "Variant pattern mismatch");
            }
            for (size_t i = 0; i < pat->item_count; i++) {
                if (!bind_pat_with_vm(vm, fr, pat->items[i], vr->items[i], s, e)) return false;
            }
            return true;
        }
        case PAT_RECORD: {
            if (rush_is_obj_kind(v, OBJ_RECORD)) {
                RushObjRecord *rc = (RushObjRecord *)rush_as_obj(v);
                for (size_t i = 0; i < pat->field_count; i++) {
                    RushVal fv = RUSH_VAL_NULL;
                    if (!rush_record_get(rc, pat->field_keys[i], &fv)) return rush_vm_err(vm, s, e, "Missing record field");
                    if (!bind_pat_with_vm(vm, fr, pat->field_pats[i], fv, s, e)) return false;
                }
                return true;
            }
            if (rush_is_obj_kind(v, OBJ_STRUCT)) {
                RushObjStruct *st = (RushObjStruct *)rush_as_obj(v);
                for (size_t i = 0; i < pat->field_count; i++) {
                    bool found = false;
                    RushVal fv = RUSH_VAL_NULL;
                    for (size_t j = 0; j < st->len; j++) {
                        if (strcmp(st->fields[j], pat->field_keys[i]) == 0) {
                            found = true; fv = st->values[j]; break;
                        }
                    }
                    if (!found) return rush_vm_err(vm, s, e, "Missing struct field");
                    if (!bind_pat_with_vm(vm, fr, pat->field_pats[i], fv, s, e)) return false;
                }
                return true;
            }
            return rush_vm_err(vm, s, e, "Record pattern mismatch");
        }
        default: {
            bool ok = false;
            match_pat_rec(pat, v, false, fr, &ok);
            return ok ? true : rush_vm_err(vm, s, e, "Pattern match failure");
        }
    }
}

/* Flatten/pull sequence items lazily via callback */
typedef bool (*SeqEmitFn)(RushVm *vm, void *user, RushVal item, bool *stop, uint32_t s, uint32_t e);

static bool iter_seq(RushVm *vm, RushVal seq, SeqEmitFn emit_fn, void *user, bool *stop, uint32_t s, uint32_t e);

typedef struct MapEnv {
    SeqEmitFn down;
    void *down_user;
    RushVal fn;
} MapEnv;

static bool on_map_item(RushVm *vm, void *user, RushVal item, bool *stop, uint32_t s, uint32_t e) {
    MapEnv *me = (MapEnv *)user;
    RushVal mapped = RUSH_VAL_NULL;
    if (!rush_vm_invoke_callable(vm, me->fn, &item, 1, &mapped, s, e)) return false;
    return me->down(vm, me->down_user, mapped, stop, s, e);
}

typedef struct FilterEnv {
    SeqEmitFn down;
    void *down_user;
    RushVal pred;
} FilterEnv;

static bool on_filter_item(RushVm *vm, void *user, RushVal item, bool *stop, uint32_t s, uint32_t e) {
    FilterEnv *fe = (FilterEnv *)user;
    RushVal res = RUSH_VAL_NULL;
    if (!rush_vm_invoke_callable(vm, fe->pred, &item, 1, &res, s, e)) return false;
    if (!rush_is_bool(res)) return rush_vm_err(vm, s, e, "Predicate must return bool");
    if (!rush_as_bool(res)) return true;
    return fe->down(vm, fe->down_user, item, stop, s, e);
}

typedef struct FlatMapEnv {
    SeqEmitFn down;
    void *down_user;
    RushVal fn;
} FlatMapEnv;

static bool on_flat_map_item(RushVm *vm, void *user, RushVal item, bool *stop, uint32_t s, uint32_t e) {
    FlatMapEnv *fe = (FlatMapEnv *)user;
    RushVal sub = RUSH_VAL_NULL;
    if (!rush_vm_invoke_callable(vm, fe->fn, &item, 1, &sub, s, e)) return false;
    return iter_seq(vm, sub, fe->down, fe->down_user, stop, s, e);
}

typedef struct TakeEnv {
    SeqEmitFn down;
    void *down_user;
    size_t rem;
} TakeEnv;

static bool on_take_item(RushVm *vm, void *user, RushVal item, bool *stop, uint32_t s, uint32_t e) {
    TakeEnv *te = (TakeEnv *)user;
    if (te->rem == 0) {
        *stop = true;
        return true;
    }
    te->rem--;
    if (!te->down(vm, te->down_user, item, stop, s, e)) return false;
    if (te->rem == 0) *stop = true;
    return true;
}

typedef struct SkipEnv {
    SeqEmitFn down;
    void *down_user;
    size_t rem;
} SkipEnv;

static bool on_skip_item(RushVm *vm, void *user, RushVal item, bool *stop, uint32_t s, uint32_t e) {
    SkipEnv *se = (SkipEnv *)user;
    if (se->rem > 0) {
        se->rem--;
        return true;
    }
    return se->down(vm, se->down_user, item, stop, s, e);
}

static bool iter_seq(RushVm *vm, RushVal seq, SeqEmitFn emit_fn, void *user, bool *stop, uint32_t s, uint32_t e) {
    if (*stop) return true;
    if (rush_is_obj_kind(seq, OBJ_LIST)) {
        RushObjList *l = (RushObjList *)rush_as_obj(seq);
        for (size_t i = 0; i < l->len; i++) {
            if (!emit_fn(vm, user, l->items[i], stop, s, e)) return false;
            if (*stop) break;
        }
        return true;
    }
    if (rush_is_obj_kind(seq, OBJ_TUPLE)) {
        RushObjTuple *t = (RushObjTuple *)rush_as_obj(seq);
        for (size_t i = 0; i < t->len; i++) {
            if (!emit_fn(vm, user, t->items[i], stop, s, e)) return false;
            if (*stop) break;
        }
        return true;
    }
    if (!rush_is_obj_kind(seq, OBJ_SEQ)) {
        return rush_vm_err(vm, s, e, "Expected list or sequence");
    }
    RushObjSeq *sq = (RushObjSeq *)rush_as_obj(seq);
    switch (sq->seq_kind) {
        case SEQ_RANGE: {
            double cur = sq->start, end = sq->end, step = sq->step;
            bool fwd = false;
            if (!check_range_bounds(vm, cur, end, step, &fwd, s, e)) return false;
            while (fwd ? (cur < end) : (cur > end)) {
                if (vm->steps_left == 0) return rush_vm_err(vm, s, e, "Step budget exceeded");
                vm->steps_left--;
                if (vm_should_cancel(vm)) {
                    return rush_vm_err(vm, s, e, "Execution cancelled");
                }
                if (!emit_fn(vm, user, rush_val_float(cur), stop, s, e)) return false;
                if (*stop) break;
                double next = cur + step;
                if (next == cur) return rush_vm_err(vm, s, e, "Range cannot advance finitely");
                cur = next;
            }
            return true;
        }
        case SEQ_LIST:
            return iter_seq(vm, sq->inner, emit_fn, user, stop, s, e);
        case SEQ_MAP: {
            MapEnv env = {.down = emit_fn, .down_user = user, .fn = sq->fn_val};
            return iter_seq(vm, sq->inner, on_map_item, &env, stop, s, e);
        }
        case SEQ_FILTER: {
            FilterEnv env = {.down = emit_fn, .down_user = user, .pred = sq->fn_val};
            return iter_seq(vm, sq->inner, on_filter_item, &env, stop, s, e);
        }
        case SEQ_FLAT_MAP: {
            FlatMapEnv env = {.down = emit_fn, .down_user = user, .fn = sq->fn_val};
            return iter_seq(vm, sq->inner, on_flat_map_item, &env, stop, s, e);
        }
        case SEQ_TAKE: {
            TakeEnv env = {.down = emit_fn, .down_user = user, .rem = sq->count_param};
            return iter_seq(vm, sq->inner, on_take_item, &env, stop, s, e);
        }
        case SEQ_SKIP: {
            SkipEnv env = {.down = emit_fn, .down_user = user, .rem = sq->count_param};
            return iter_seq(vm, sq->inner, on_skip_item, &env, stop, s, e);
        }
        case SEQ_ZIP: {
            /* Materialize both sides into lists, then zip pairs cleanly */
            RushObjList *la = NULL, *lb = NULL;
            bool oom = false;
            RushVal va = rush_make_list(&vm->heap, NULL, 0, &oom);
            RushVal vb = rush_make_list(&vm->heap, NULL, 0, &oom);
            if (!vm_check_oom(vm, oom, s, e)) return false;
            la = (RushObjList *)rush_as_obj(va);
            lb = (RushObjList *)rush_as_obj(vb);
            /* Recursive collect helpers */
            if (rush_is_obj_kind(sq->inner, OBJ_LIST)) {
                RushObjList *src_a = (RushObjList *)rush_as_obj(sq->inner);
                for (size_t i = 0; i < src_a->len; i++) rush_list_push(&vm->heap, la, src_a->items[i], &oom);
            }
            if (rush_is_obj_kind(sq->other, OBJ_LIST)) {
                RushObjList *src_b = (RushObjList *)rush_as_obj(sq->other);
                for (size_t i = 0; i < src_b->len; i++) rush_list_push(&vm->heap, lb, src_b->items[i], &oom);
            }
            if (!vm_check_oom(vm, oom, s, e)) return false;
            size_t n = la->len < lb->len ? la->len : lb->len;
            for (size_t i = 0; i < n; i++) {
                RushVal pair[2] = {la->items[i], lb->items[i]};
                RushVal tp = rush_make_tuple(&vm->heap, pair, 2, &oom);
                if (!vm_check_oom(vm, oom, s, e)) return false;
                if (!emit_fn(vm, user, tp, stop, s, e)) return false;
                if (*stop) break;
            }
            return true;
        }
    }
    return true;
}

typedef struct CollectEnv {
    RushObjList *dst;
} CollectEnv;

static bool collect_emit(RushVm *vm, void *user, RushVal item, bool *stop, uint32_t s, uint32_t e) {
    (void)stop;
    CollectEnv *ce = (CollectEnv *)user;
    bool oom = false;
    rush_list_push(&vm->heap, ce->dst, item, &oom);
    return vm_check_oom(vm, oom, s, e);
}

typedef struct FoldEnv {
    RushVal acc;
    RushVal fn;
} FoldEnv;

static bool fold_emit(RushVm *vm, void *user, RushVal item, bool *stop, uint32_t s, uint32_t e) {
    (void)stop;
    FoldEnv *fe = (FoldEnv *)user;
    RushVal args[2] = {fe->acc, item};
    return rush_vm_invoke_callable(vm, fe->fn, args, 2, &fe->acc, s, e);
}

typedef struct PredQuantEnv {
    RushVal fn;
    bool is_all;
    bool result;
} PredQuantEnv;

static bool quant_emit(RushVm *vm, void *user, RushVal item, bool *stop, uint32_t s, uint32_t e) {
    PredQuantEnv *qe = (PredQuantEnv *)user;
    RushVal res = RUSH_VAL_NULL;
    if (!rush_vm_invoke_callable(vm, qe->fn, &item, 1, &res, s, e)) return false;
    if (!rush_is_bool(res)) return rush_vm_err(vm, s, e, "Predicate must return bool");
    bool b = rush_as_bool(res);
    if (qe->is_all && !b) {
        qe->result = false;
        *stop = true;
    } else if (!qe->is_all && b) {
        qe->result = true;
        *stop = true;
    }
    return true;
}

typedef struct SumEnv {
    double acc_f;
    int64_t acc_i;
    bool all_int;
} SumEnv;

static bool sum_emit(RushVm *vm, void *user, RushVal item, bool *stop, uint32_t s, uint32_t e) {
    (void)stop;
    SumEnv *se = (SumEnv *)user;
    if (se->all_int && rush_is_int(item)) {
        se->acc_i += rush_as_int(item);
        return true;
    }
    if (se->all_int) {
        se->acc_f = (double)se->acc_i;
        se->all_int = false;
    }
    double d;
    if (!rush_read_number(item, &d)) return rush_vm_err(vm, s, e, "sum requires numbers");
    se->acc_f += d;
    return true;
}

typedef struct CountEnv {
    int64_t count;
} CountEnv;

static bool count_emit(RushVm *vm, void *user, RushVal item, bool *stop, uint32_t s, uint32_t e) {
    (void)vm; (void)item; (void)stop; (void)s; (void)e;
    ((CountEnv *)user)->count++;
    return true;
}

static bool eval_binop(RushVm *vm, uint8_t op, RushVal l, RushVal r, RushVal *out, uint32_t s, uint32_t e) {
    if (op == OP_EQ || op == OP_NEQ) {
        bool eq = rush_values_equal(l, r);
        *out = rush_val_bool(op == OP_EQ ? eq : !eq);
        return true;
    }
    if (rush_is_int(l) && rush_is_int(r)) {
        int64_t a = rush_as_int(l), b = rush_as_int(r);
        int64_t res = 0;
        bool oom = false;
        switch (op) {
            case OP_ADD:
                if (__builtin_add_overflow(a, b, &res)) return rush_vm_err(vm, s, e, "Integer overflow");
                *out = rush_val_int(&vm->heap, res, &oom);
                return vm_check_oom(vm, oom, s, e);
            case OP_SUB:
                if (__builtin_sub_overflow(a, b, &res)) return rush_vm_err(vm, s, e, "Integer overflow");
                *out = rush_val_int(&vm->heap, res, &oom);
                return vm_check_oom(vm, oom, s, e);
            case OP_MUL:
                if (__builtin_mul_overflow(a, b, &res)) return rush_vm_err(vm, s, e, "Integer overflow");
                *out = rush_val_int(&vm->heap, res, &oom);
                return vm_check_oom(vm, oom, s, e);
            case OP_DIV:
                if (b == 0) return rush_vm_err(vm, s, e, "Division by zero");
                if (a == INT64_MIN && b == -1) return rush_vm_err(vm, s, e, "Integer overflow");
                *out = rush_val_int(&vm->heap, a / b, &oom);
                return vm_check_oom(vm, oom, s, e);
            case OP_MOD:
                if (b == 0) return rush_vm_err(vm, s, e, "Division by zero");
                if (a == INT64_MIN && b == -1) return rush_vm_err(vm, s, e, "Integer overflow");
                *out = rush_val_int(&vm->heap, a % b, &oom);
                return vm_check_oom(vm, oom, s, e);
            case OP_BIT_AND: *out = rush_val_int(&vm->heap, a & b, &oom); return vm_check_oom(vm, oom, s, e);
            case OP_BIT_OR: *out = rush_val_int(&vm->heap, a | b, &oom); return vm_check_oom(vm, oom, s, e);
            case OP_BIT_XOR: *out = rush_val_int(&vm->heap, a ^ b, &oom); return vm_check_oom(vm, oom, s, e);
            case OP_SHL:
                if (b < 0 || b >= 64) return rush_vm_err(vm, s, e, "Shift count out of range");
                *out = rush_val_int(&vm->heap, (int64_t)((uint64_t)a << (uint64_t)b), &oom);
                return vm_check_oom(vm, oom, s, e);
            case OP_SHR:
                if (b < 0 || b >= 64) return rush_vm_err(vm, s, e, "Shift count out of range");
                *out = rush_val_int(&vm->heap, a >> b, &oom);
                return vm_check_oom(vm, oom, s, e);
            case OP_LT: *out = rush_val_bool(a < b); return true;
            case OP_LE: *out = rush_val_bool(a <= b); return true;
            case OP_GT: *out = rush_val_bool(a > b); return true;
            case OP_GE: *out = rush_val_bool(a >= b); return true;
            case OP_POW: {
                if (b < 0) return rush_vm_err(vm, s, e, "Negative exponent on int");
                double rpow = pow((double)a, (double)b);
                *out = rush_val_float(rpow);
                return true;
            }
            default:
                break;
        }
    }

    if (op == OP_BIT_AND || op == OP_BIT_OR || op == OP_BIT_XOR || op == OP_SHL || op == OP_SHR) {
        int64_t a, b;
        if (!rush_as_exact_i64(l, &a) || !rush_as_exact_i64(r, &b)) {
            return rush_vm_err(vm, s, e, "Bitwise operations require integer operands");
        }
        bool oom = false;
        int64_t res = 0;
        if (op == OP_BIT_AND) res = a & b;
        else if (op == OP_BIT_OR) res = a | b;
        else if (op == OP_BIT_XOR) res = a ^ b;
        else if (op == OP_SHL) {
            if (b < 0 || b >= 64) return rush_vm_err(vm, s, e, "Shift count out of range");
            res = (int64_t)((uint64_t)a << (uint64_t)b);
        } else {
            if (b < 0 || b >= 64) return rush_vm_err(vm, s, e, "Shift count out of range");
            res = a >> b;
        }
        *out = rush_val_int(&vm->heap, res, &oom);
        return vm_check_oom(vm, oom, s, e);
    }

    /* Mixed Int and Number: exact-integer float promotes to Int arithmetic (matches Rush spec) */
    if ((rush_is_int(l) && rush_is_float(r)) || (rush_is_float(l) && rush_is_int(r))) {
        bool left_is_int = rush_is_int(l);
        int64_t iv = left_is_int ? rush_as_int(l) : rush_as_int(r);
        double fv = left_is_int ? rush_as_float(r) : rush_as_float(l);
        if (op == OP_LT || op == OP_LE || op == OP_GT || op == OP_GE) {
            int cmp = left_is_int ? rush_int_f64_cmp(iv, fv) : -rush_int_f64_cmp(iv, fv);
            if (cmp == 2 || cmp == -2) {
                *out = RUSH_VAL_FALSE;
                return true;
            }
            bool b = op == OP_LT ? (cmp < 0)
                   : op == OP_LE ? (cmp <= 0)
                   : op == OP_GT ? (cmp > 0) : (cmp >= 0);
            *out = rush_val_bool(b);
            return true;
        }
        if (isfinite(fv) && trunc(fv) == fv && fabs(fv) <= 9007199254740991.0) {
            int64_t fi = (int64_t)fv;
            int64_t a = left_is_int ? iv : fi;
            int64_t b = left_is_int ? fi : iv;
            int64_t res = 0;
            bool oom = false;
            switch (op) {
                case OP_ADD:
                    if (__builtin_add_overflow(a, b, &res)) return rush_vm_err(vm, s, e, "Integer overflow");
                    *out = rush_val_int(&vm->heap, res, &oom);
                    return vm_check_oom(vm, oom, s, e);
                case OP_SUB:
                    if (__builtin_sub_overflow(a, b, &res)) return rush_vm_err(vm, s, e, "Integer overflow");
                    *out = rush_val_int(&vm->heap, res, &oom);
                    return vm_check_oom(vm, oom, s, e);
                case OP_MUL:
                    if (__builtin_mul_overflow(a, b, &res)) return rush_vm_err(vm, s, e, "Integer overflow");
                    *out = rush_val_int(&vm->heap, res, &oom);
                    return vm_check_oom(vm, oom, s, e);
                case OP_DIV:
                    if (b == 0) return rush_vm_err(vm, s, e, "Division by zero");
                    *out = rush_val_int(&vm->heap, a / b, &oom);
                    return vm_check_oom(vm, oom, s, e);
                case OP_MOD:
                    if (b == 0) return rush_vm_err(vm, s, e, "Division by zero");
                    *out = rush_val_int(&vm->heap, a % b, &oom);
                    return vm_check_oom(vm, oom, s, e);
                default:
                    break;
            }
        }
    }

    /* String concatenation */
    if (op == OP_ADD && rush_is_obj_kind(l, OBJ_STR) && rush_is_obj_kind(r, OBJ_STR)) {
        RushObjStr *sa = (RushObjStr *)rush_as_obj(l);
        RushObjStr *sb = (RushObjStr *)rush_as_obj(r);
        size_t tot = (size_t)sa->len + (size_t)sb->len;
        char *buf = malloc(tot + 1);
        memcpy(buf, sa->data, sa->len);
        memcpy(buf + sa->len, sb->data, sb->len);
        buf[tot] = '\0';
        bool oom = false;
        *out = rush_make_str(&vm->heap, buf, tot, &oom);
        free(buf);
        return vm_check_oom(vm, oom, s, e);
    }

    /* SIMD Vector operations */
    if (rush_is_obj_kind(l, OBJ_VEC) && rush_is_obj_kind(r, OBJ_VEC)) {
        RushVec a = ((RushObjVec *)rush_as_obj(l))->vec;
        RushVec b = ((RushObjVec *)rush_as_obj(r))->vec;
        if (a.dim != b.dim) return rush_vm_err(vm, s, e, "Vector dimension mismatch");
        RushVec rv;
        if (op == OP_ADD) rv = rush_simd_vec_add(a, b);
        else if (op == OP_SUB) rv = rush_simd_vec_sub(a, b);
        else if (op == OP_MUL) rv = rush_simd_vec_mul(a, b);
        else if (op == OP_DIV) rv = rush_simd_vec_div(a, b);
        else return rush_vm_err(vm, s, e, "Unsupported vector operation");
        if (!rush_vec_is_finite(rv)) return rush_vm_err(vm, s, e, "Non-finite vector result");
        bool oom = false;
        *out = rush_make_vec(&vm->heap, rv, &oom);
        return vm_check_oom(vm, oom, s, e);
    }
    if (rush_is_obj_kind(l, OBJ_VEC) && (op == OP_MUL || op == OP_DIV)) {
        double sc;
        if (!rush_read_number(r, &sc)) return rush_vm_err(vm, s, e, "Expected numeric scalar");
        RushVec a = ((RushObjVec *)rush_as_obj(l))->vec;
        RushVec rv = (op == OP_MUL) ? rush_simd_vec_scale(a, sc) : rush_simd_vec_div_scalar(a, sc);
        if (!rush_vec_is_finite(rv)) return rush_vm_err(vm, s, e, "Non-finite vector result");
        bool oom = false;
        *out = rush_make_vec(&vm->heap, rv, &oom);
        return vm_check_oom(vm, oom, s, e);
    }
    if (rush_is_obj_kind(r, OBJ_VEC) && op == OP_MUL) {
        double sc;
        if (!rush_read_number(l, &sc)) return rush_vm_err(vm, s, e, "Expected numeric scalar");
        RushVec b = ((RushObjVec *)rush_as_obj(r))->vec;
        RushVec rv = rush_simd_vec_scale(b, sc);
        if (!rush_vec_is_finite(rv)) return rush_vm_err(vm, s, e, "Non-finite vector result");
        bool oom = false;
        *out = rush_make_vec(&vm->heap, rv, &oom);
        return vm_check_oom(vm, oom, s, e);
    }

    /* Matrix multiply */
    if (op == OP_MUL && rush_is_obj_kind(l, OBJ_MAT4) && rush_is_obj_kind(r, OBJ_MAT4)) {
        const RushMat4 *a = &((RushObjMat4 *)rush_as_obj(l))->mat;
        const RushMat4 *b = &((RushObjMat4 *)rush_as_obj(r))->mat;
        bool oom = false;
        *out = rush_make_mat4(&vm->heap, rush_simd_mat4_mul(a, b), &oom);
        return vm_check_oom(vm, oom, s, e);
    }

    /* Numeric float arithmetic */
    double a, b;
    if (!rush_read_number(l, &a) || !rush_read_number(r, &b)) {
        return rush_vm_err(vm, s, e, "Incompatible operand types");
    }
    switch (op) {
        case OP_ADD: *out = rush_val_float(a + b); return true;
        case OP_SUB: *out = rush_val_float(a - b); return true;
        case OP_MUL: *out = rush_val_float(a * b); return true;
        case OP_DIV:
            if (b == 0.0) return rush_vm_err(vm, s, e, "Division by zero");
            *out = rush_val_float(a / b);
            return true;
        case OP_MOD:
            if (b == 0.0) return rush_vm_err(vm, s, e, "Division by zero");
            *out = rush_val_float(rush_exact_remainder(a, b));
            return true;
        case OP_POW: *out = rush_val_float(pow(a, b)); return true;
        case OP_LT: *out = rush_val_bool(a < b); return true;
        case OP_LE: *out = rush_val_bool(a <= b); return true;
        case OP_GT: *out = rush_val_bool(a > b); return true;
        case OP_GE: *out = rush_val_bool(a >= b); return true;
        default: return rush_vm_err(vm, s, e, "Unsupported binary operation");
    }
}

/* ---------------- Async Tasks & Parallel Helpers ---------------- */

static bool vm_run_loop(RushVm *vm, size_t stop_frame_depth);

static void vm_init_worker_vm(
    RushVm *w,
    RushBytecodeProgram *prog,
    RushTaskGroup *group,
    RushLimits limits
) {
    memset(w, 0, sizeof(*w));
    w->prog = prog;
    rush_heap_init(&w->heap, limits.max_heap_bytes ? limits.max_heap_bytes : 64u * 1024u * 1024u, false);
    w->limits = limits;
    w->steps_left = limits.max_steps ? limits.max_steps : 1000000ULL;
    if (w->limits.max_depth == 0) w->limits.max_depth = 512;
    w->group = group;
    w->stack_cap = 256;
    w->stack = malloc(w->stack_cap * sizeof(RushVal));
    w->frame_cap = 64;
    w->frames = malloc(w->frame_cap * sizeof(RushVmCallFrame));
}

static void vm_destroy_worker_vm(RushVm *w) {
    rush_heap_destroy(&w->heap);
    free(w->stack);
    free(w->frames);
}

static void vm_task_run_body(RushVmTask *t) {
    RushTaskGroup *grp = t->group;

    if (atomic_load_explicit(&t->cancel_flag, memory_order_acquire) ||
        rush_group_is_cancelled(grp)) {
        snprintf(t->error_msg, sizeof(t->error_msg), "Execution cancelled");
        atomic_store_explicit(&t->state, 2u, memory_order_release);
        return;
    }

    RushLimits wlim = t->limits;
    wlim.cancel_flag = &t->cancel_flag;

    RushVm wvm;
    vm_init_worker_vm(&wvm, t->prog, grp, wlim);

    bool oom = false;
    RushVal callee = rush_val_deep_clone(&wvm.heap, t->closure_val, &oom);
    RushVal *wargs = t->argc ? malloc(t->argc * sizeof(RushVal)) : NULL;
    for (size_t i = 0; i < t->argc && !oom; i++) {
        wargs[i] = rush_val_deep_clone(&wvm.heap, t->args[i], &oom);
    }

    RushVal res = RUSH_VAL_NULL;
    bool ok = false;
    if (!oom) {
        RushObjClosure *cl = (RushObjClosure *)rush_as_obj(callee);
        const RushChunk *target = cl->fn;
        if (t->argc != target->arity) {
            rush_vm_err(&wvm, 0, 0, "Argument count mismatch");
        } else {
            /* Run synchronous body directly on worker VM even though target->is_async is true */
            RushObjUpval **cells = NULL;
            size_t needed = target->local_count;
            while (wvm.stack_cap < needed + 16u) {
                wvm.stack_cap *= 2u;
                wvm.stack = realloc(wvm.stack, wvm.stack_cap * sizeof(RushVal));
            }
            for (size_t i = 0; i < t->argc; i++) wvm.stack[i] = wargs[i];
            for (size_t k = t->argc; k < needed; k++) wvm.stack[k] = RUSH_VAL_NULL;
            wvm.stack_len = needed;
            /* Use eval helper after ensuring cells allocated */
            if (!target->captured_locals) {
                cells = NULL;
                ok = true;
            } else {
                bool coom = false;
                cells = rush_heap_alloc_raw(&wvm.heap, target->local_count * sizeof(RushObjUpval *), &coom);
                ok = !coom;
            }
            if (ok) {
                wvm.frames[wvm.frame_count++] = (RushVmCallFrame){
                    .closure = cl,
                    .chunk = target,
                    .ip = 0,
                    .stack_base = 0,
                    .cells = cells,
                    .cell_count = target->local_count,
                };
                ok = vm_run_loop(&wvm, 0);
                if (ok) res = vm_pop(&wvm);
            }
        }
    } else {
        rush_vm_err(&wvm, 0, 0, "Memory limit exceeded");
    }

    if (ok) {
        bool ro = false;
        t->res_val = rush_val_deep_clone(&t->res_heap, res, &ro);
        if (ro) {
            snprintf(t->error_msg, sizeof(t->error_msg), "Memory limit exceeded");
            atomic_store_explicit(&t->state, 2u, memory_order_release);
        } else {
            atomic_store_explicit(&t->state, 1u, memory_order_release);
        }
    } else {
        snprintf(t->error_msg, sizeof(t->error_msg), "%s",
                 wvm.has_error ? wvm.error_msg : "Async task error");
        t->err_start = wvm.err_start;
        t->err_end = wvm.err_end;
        atomic_store_explicit(&t->state, 2u, memory_order_release);
    }

    free(wargs);
    vm_destroy_worker_vm(&wvm);
}

static void vm_task_worker(void *arg) {
    RushVmTask *t = (RushVmTask *)arg;
    RushTaskGroup *grp = t->group;
    if (!atomic_exchange_explicit(&t->claimed, true, memory_order_acq_rel)) {
        vm_task_run_body(t);
    }
    rush_group_task_end(grp);
    rush_vm_task_release(t);
}

static bool vm_spawn_async_task(
    RushVm *vm,
    RushVal callee,
    const RushVal *args,
    size_t argc,
    RushVal *out,
    uint32_t s,
    uint32_t e
) {
    RushObjClosure *cl = (RushObjClosure *)rush_as_obj(callee);
    if (argc != cl->fn->arity) {
        return rush_vm_err(vm, s, e, "Argument count mismatch");
    }
    RushVmTask *t = aligned_alloc(64, ((sizeof(RushVmTask) + 63u) / 64u) * 64u);
    memset(t, 0, sizeof(*t));
    atomic_init(&t->refs, 1u); /* worker holds this ref; rush_make_task retains caller ref */
    atomic_init(&t->state, 0u);
    atomic_init(&t->claimed, false);
    atomic_init(&t->cancel_flag, false);
    t->group = vm->group;
    t->prog = vm->prog;
    t->limits = vm->limits;
    if (t->limits.max_steps == 0) t->limits.max_steps = 1000000ULL;
    size_t hlim = t->limits.max_heap_bytes ? t->limits.max_heap_bytes : (64u * 1024u * 1024u);
    rush_heap_init(&t->arg_heap, hlim, false);
    rush_heap_init(&t->res_heap, hlim, false);

    bool oom = false;
    t->closure_val = rush_val_deep_clone(&t->arg_heap, callee, &oom);
    t->argc = argc;
    t->args = argc ? malloc(argc * sizeof(RushVal)) : NULL;
    for (size_t i = 0; i < argc && !oom; i++) {
        t->args[i] = rush_val_deep_clone(&t->arg_heap, args[i], &oom);
    }
    RushVal handle = oom ? RUSH_VAL_NULL : rush_make_task(&vm->heap, t, &oom);
    if (oom) {
        rush_vm_task_release(t);
        return rush_vm_err(vm, s, e, "Memory limit exceeded");
    }
    rush_group_task_begin(vm->group);
    rush_pool_submit(vm_task_worker, t);
    *out = handle;
    return true;
}

static bool vm_await_task(RushVm *vm, RushVal v, RushVal *out, uint32_t s, uint32_t e) {
    if (!rush_is_obj_kind(v, OBJ_TASK)) {
        *out = v;
        return true;
    }
    RushVmTask *t = ((RushObjTask *)rush_as_obj(v))->task;
    uint32_t spin = 0;
    for (;;) {
        uint32_t st = atomic_load_explicit(&t->state, memory_order_acquire);
        if (st != 0u) {
            if (st == 2u) {
                return rush_vm_err(vm, t->err_start ? t->err_start : s,
                                   t->err_end ? t->err_end : e, t->error_msg);
            }
            bool oom = false;
            *out = rush_val_deep_clone(&vm->heap, t->res_val, &oom);
            return vm_check_oom(vm, oom, s, e);
        }
        if (vm_should_cancel(vm)) {
            atomic_store_explicit(&t->cancel_flag, true, memory_order_release);
            return rush_vm_err(vm, s, e, "Execution cancelled");
        }
        if (!atomic_exchange_explicit(&t->claimed, true, memory_order_acq_rel)) {
            vm_task_run_body(t);
            continue;
        }
        rush_cpu_relax();
        if ((++spin & 63u) == 0u) sched_yield();
    }
}

/* Decompose `[range_iter -> (map|filter)*]` pipeline for parallel chunk execution without materialization */
typedef struct VmPipeStage {
    bool is_filter;
    RushVal fn;
} VmPipeStage;

static bool vm_decompose_range_pipe(
    RushVal seq,
    double *out_start,
    double *out_end,
    double *out_step,
    VmPipeStage *stages,
    size_t max_stages,
    size_t *out_n_stages
) {
    size_t n = 0;
    VmPipeStage rev[16];
    RushVal cur = seq;
    while (rush_is_obj_kind(cur, OBJ_SEQ)) {
        const RushObjSeq *sq = (const RushObjSeq *)rush_as_obj(cur);
        if (sq->seq_kind == SEQ_RANGE) {
            *out_start = sq->start;
            *out_end = sq->end;
            *out_step = sq->step;
            for (size_t i = 0; i < n; i++) {
                stages[i] = rev[n - 1u - i];
            }
            *out_n_stages = n;
            return true;
        }
        if ((sq->seq_kind == SEQ_MAP || sq->seq_kind == SEQ_FILTER) && n < max_stages && n < 16u) {
            rev[n++] = (VmPipeStage){
                .is_filter = (sq->seq_kind == SEQ_FILTER),
                .fn = sq->fn_val,
            };
            cur = sq->inner;
            continue;
        }
        return false;
    }
    return false;
}

typedef enum VmParKind {
    PAR_OP_SUM = 0,
    PAR_OP_COUNT,
    PAR_OP_FOLD,
    PAR_OP_MAP,
    PAR_OP_FOR,
} VmParKind;

typedef struct VmParJob {
    VmParKind kind;
    RushBytecodeProgram *prog;
    RushTaskGroup *group;
    RushLimits limits;
    double r_start;
    double r_step;
    size_t idx_start;
    size_t idx_end;
    const VmPipeStage *stages;
    size_t n_stages;
    const RushVal *slice_items; /* optional non-range sequence items */
    RushVal op_fn;
    RushVal init_acc;
    RushHeap res_heap;
    RushVal out_val;
    int64_t count_out;
    double sum_f;
    int64_t sum_i;
    bool sum_all_int;
    bool ok;
    char err_msg[256];
    uint32_t err_s, err_e;
    _Atomic uint32_t *done_count;
} VmParJob;

static void vm_par_chunk_run(VmParJob *j) {
    RushVm wvm;
    vm_init_worker_vm(&wvm, j->prog, j->group, j->limits);

    bool oom = false;
    VmPipeStage wstages[16];
    for (size_t k = 0; k < j->n_stages && !oom; k++) {
        wstages[k].is_filter = j->stages[k].is_filter;
        wstages[k].fn = rush_val_deep_clone(&wvm.heap, j->stages[k].fn, &oom);
    }
    RushVal wfn = RUSH_VAL_NULL;
    if (!oom && (j->kind == PAR_OP_FOLD || j->kind == PAR_OP_MAP || j->kind == PAR_OP_FOR)) {
        wfn = rush_val_deep_clone(&wvm.heap, j->op_fn, &oom);
    }
    RushVal wacc = RUSH_VAL_NULL;
    if (!oom && j->kind == PAR_OP_FOLD) {
        wacc = rush_val_deep_clone(&wvm.heap, j->init_acc, &oom);
    }
    RushObjList *map_list = NULL;
    RushVal map_list_v = RUSH_VAL_NULL;
    if (!oom && j->kind == PAR_OP_MAP) {
        map_list_v = rush_make_list(&wvm.heap, NULL, 0, &oom);
        if (!oom) map_list = (RushObjList *)rush_as_obj(map_list_v);
    }

    j->sum_f = 0.0;
    j->sum_i = 0;
    j->sum_all_int = true;
    j->count_out = 0;
    bool ok = !oom;
    if (oom) rush_vm_err(&wvm, j->err_s, j->err_e, "Memory limit exceeded");

    for (size_t i = j->idx_start; i < j->idx_end && ok; i++) {
        if (wvm.steps_left == 0) {
            ok = rush_vm_err(&wvm, j->err_s, j->err_e, "Step budget exceeded");
            break;
        }
        wvm.steps_left--;
        if ((i & 255u) == 0 && vm_should_cancel(&wvm)) {
            ok = rush_vm_err(&wvm, j->err_s, j->err_e, "Execution cancelled");
            break;
        }

        if (j->kind == PAR_OP_FOR) {
            RushVal idx_v = rush_val_int(&wvm.heap, (int64_t)j->r_start + (int64_t)i, &oom);
            if (!vm_check_oom(&wvm, oom, j->err_s, j->err_e)) { ok = false; break; }
            RushVal dummy = RUSH_VAL_NULL;
            if (!rush_vm_invoke_callable(&wvm, wfn, &idx_v, 1, &dummy, j->err_s, j->err_e)) {
                ok = false; break;
            }
            continue;
        }

        RushVal item = j->slice_items
            ? rush_val_deep_clone(&wvm.heap, j->slice_items[i], &oom)
            : rush_val_float(j->r_start + (double)i * j->r_step);
        if (!vm_check_oom(&wvm, oom, j->err_s, j->err_e)) { ok = false; break; }

        bool passed = true;
        for (size_t s = 0; s < j->n_stages; s++) {
            RushVal outv = RUSH_VAL_NULL;
            if (!rush_vm_invoke_callable(&wvm, wstages[s].fn, &item, 1, &outv, j->err_s, j->err_e)) {
                ok = false; break;
            }
            if (wstages[s].is_filter) {
                if (!rush_is_bool(outv)) {
                    ok = rush_vm_err(&wvm, j->err_s, j->err_e, "Predicate must return bool");
                    break;
                }
                if (!rush_as_bool(outv)) { passed = false; break; }
            } else {
                item = outv;
            }
        }
        if (!ok) break;
        if (!passed) continue;

        switch (j->kind) {
            case PAR_OP_SUM: {
                if (j->sum_all_int && rush_is_int(item)) {
                    int64_t iv = rush_as_int(item);
                    int64_t next;
                    if (__builtin_add_overflow(j->sum_i, iv, &next)) {
                        j->sum_all_int = false;
                        j->sum_f = (double)j->sum_i + (double)iv;
                    } else {
                        j->sum_i = next;
                    }
                } else {
                    double dv = 0.0;
                    if (!rush_read_number(item, &dv)) {
                        ok = rush_vm_err(&wvm, j->err_s, j->err_e, "par_sum requires numeric items");
                        break;
                    }
                    if (j->sum_all_int) {
                        j->sum_f = (double)j->sum_i;
                        j->sum_all_int = false;
                    }
                    j->sum_f += dv;
                }
                break;
            }
            case PAR_OP_COUNT:
                j->count_out++;
                break;
            case PAR_OP_FOLD: {
                RushVal fargs[2] = {wacc, item};
                if (!rush_vm_invoke_callable(&wvm, wfn, fargs, 2, &wacc, j->err_s, j->err_e)) {
                    ok = false;
                }
                break;
            }
            case PAR_OP_MAP: {
                RushVal mapped = RUSH_VAL_NULL;
                if (!rush_vm_invoke_callable(&wvm, wfn, &item, 1, &mapped, j->err_s, j->err_e)) {
                    ok = false;
                } else {
                    rush_list_push(&wvm.heap, map_list, mapped, &oom);
                    if (!vm_check_oom(&wvm, oom, j->err_s, j->err_e)) ok = false;
                }
                break;
            }
            case PAR_OP_FOR:
                break;
        }
    }

    if (ok) {
        if (j->kind == PAR_OP_FOLD) {
            bool ro = false;
            j->out_val = rush_val_deep_clone(&j->res_heap, wacc, &ro);
            if (ro) ok = rush_vm_err(&wvm, j->err_s, j->err_e, "Memory limit exceeded");
        } else if (j->kind == PAR_OP_MAP) {
            bool ro = false;
            j->out_val = rush_val_deep_clone(&j->res_heap, map_list_v, &ro);
            if (ro) ok = rush_vm_err(&wvm, j->err_s, j->err_e, "Memory limit exceeded");
        }
    }
    j->ok = ok;
    if (!ok) {
        snprintf(j->err_msg, sizeof(j->err_msg), "%s",
                 wvm.has_error ? wvm.error_msg : "Parallel execution error");
    }

    vm_destroy_worker_vm(&wvm);
}

static void vm_par_chunk_worker(void *arg) {
    VmParJob *j = (VmParJob *)arg;
    vm_par_chunk_run(j);
    rush_group_task_end(j->group);
    atomic_fetch_add_explicit(j->done_count, 1u, memory_order_release);
}

static bool eval_par_op(
    RushVm *vm,
    VmParKind kind,
    RushVal seq,
    RushVal op_fn,
    RushVal init_acc,
    int64_t for_start,
    int64_t for_end,
    RushVal *out,
    uint32_t s,
    uint32_t e
) {
    double r_start = 0.0, r_end = 0.0, r_step = 1.0;
    VmPipeStage stages[16];
    size_t n_stages = 0;
    size_t total_items = 0;
    const RushVal *slice_items = NULL;
    RushVal temp_list = RUSH_VAL_NULL;

    if (kind == PAR_OP_FOR) {
        if (for_end <= for_start) {
            *out = RUSH_VAL_NULL;
            return true;
        }
        r_start = (double)for_start;
        r_step = 1.0;
        total_items = (size_t)(for_end - for_start);
    } else if (vm_decompose_range_pipe(seq, &r_start, &r_end, &r_step, stages, 16, &n_stages)) {
        bool fwd = false;
        if (!check_range_bounds(vm, r_start, r_end, r_step, &fwd, s, e)) return false;
        if (fwd ? (r_start >= r_end) : (r_start <= r_end)) {
            if (kind == PAR_OP_SUM || kind == PAR_OP_COUNT) *out = rush_val_int(&vm->heap, 0, NULL);
            else if (kind == PAR_OP_FOLD) *out = init_acc;
            else if (kind == PAR_OP_MAP) {
                bool oom = false;
                *out = rush_make_list(&vm->heap, NULL, 0, &oom);
                return vm_check_oom(vm, oom, s, e);
            }
            return true;
        }
        double n_d = ceil((r_end - r_start) / r_step);
        if (!isfinite(n_d) || n_d < 0.0) n_d = 0.0;
        total_items = (size_t)n_d;
        /* Adjust off-by-one float boundary so r_start + i*r_step stays strictly within end */
        while (total_items > 0) {
            double last = r_start + (double)(total_items - 1u) * r_step;
            if (fwd ? (last < r_end) : (last > r_end)) break;
            total_items--;
        }
    } else if (rush_is_obj_kind(seq, OBJ_LIST)) {
        const RushObjList *l = (const RushObjList *)rush_as_obj(seq);
        total_items = l->len;
        slice_items = l->items;
    } else if (rush_is_obj_kind(seq, OBJ_TUPLE)) {
        const RushObjTuple *t = (const RushObjTuple *)rush_as_obj(seq);
        total_items = t->len;
        slice_items = t->items;
    } else {
        /* Materialize complex lazy sequences (zip/take/skip/flat_map) into temporary list */
        bool oom = false;
        temp_list = rush_make_list(&vm->heap, NULL, 0, &oom);
        if (!vm_check_oom(vm, oom, s, e)) return false;
        CollectEnv cenv = {.dst = (RushObjList *)rush_as_obj(temp_list)};
        bool stop = false;
        if (!iter_seq(vm, seq, collect_emit, &cenv, &stop, s, e)) return false;
        const RushObjList *l = cenv.dst;
        total_items = l->len;
        slice_items = l->items;
    }

    if (total_items == 0) {
        if (kind == PAR_OP_SUM || kind == PAR_OP_COUNT) *out = rush_val_int(&vm->heap, 0, NULL);
        else if (kind == PAR_OP_FOLD) *out = init_acc;
        else if (kind == PAR_OP_MAP) {
            bool oom = false;
            *out = rush_make_list(&vm->heap, NULL, 0, &oom);
            return vm_check_oom(vm, oom, s, e);
        }
        return true;
    }

    uint32_t nt = rush_runtime_num_threads();
    size_t n_chunks = (size_t)nt * 2u;
    if (total_items < 64u) n_chunks = 1u;
    else if (n_chunks > total_items) n_chunks = total_items;
    if (n_chunks > 64u) n_chunks = 64u;

    VmParJob jobs[64];
    memset(jobs, 0, n_chunks * sizeof(VmParJob));
    _Atomic uint32_t done = 0;

    size_t base_sz = total_items / n_chunks;
    size_t rem = total_items % n_chunks;
    size_t cur = 0;
    for (size_t c = 0; c < n_chunks; c++) {
        size_t len = base_sz + (c < rem ? 1u : 0u);
        jobs[c].kind = kind;
        jobs[c].prog = vm->prog;
        jobs[c].group = vm->group;
        jobs[c].limits = vm->limits;
        jobs[c].r_start = r_start;
        jobs[c].r_step = r_step;
        jobs[c].idx_start = cur;
        jobs[c].idx_end = cur + len;
        jobs[c].stages = stages;
        jobs[c].n_stages = n_stages;
        jobs[c].slice_items = slice_items;
        jobs[c].op_fn = op_fn;
        jobs[c].init_acc = init_acc;
        rush_heap_init(&jobs[c].res_heap, vm->limits.max_heap_bytes ? vm->limits.max_heap_bytes : (64u * 1024u * 1024u), false);
        jobs[c].err_s = s;
        jobs[c].err_e = e;
        jobs[c].done_count = &done;
        cur += len;
        if (c > 0) {
            rush_group_task_begin(vm->group);
            rush_pool_submit(vm_par_chunk_worker, &jobs[c]);
        }
    }

    vm_par_chunk_run(&jobs[0]);

    uint32_t spin = 0;
    while (atomic_load_explicit(&done, memory_order_acquire) < (uint32_t)(n_chunks - 1u)) {
        rush_cpu_relax();
        if ((++spin & 63u) == 0u) sched_yield();
    }

    bool ok = true;
    for (size_t c = 0; c < n_chunks; c++) {
        if (!jobs[c].ok) {
            rush_vm_err(vm, s, e, jobs[c].err_msg);
            ok = false;
            break;
        }
    }

    bool oom = false;
    if (ok) {
        switch (kind) {
            case PAR_OP_SUM: {
                bool all_int = true;
                int64_t si = 0;
                double sf = 0.0;
                for (size_t c = 0; c < n_chunks; c++) {
                    if (all_int && jobs[c].sum_all_int) {
                        int64_t nxt;
                        if (__builtin_add_overflow(si, jobs[c].sum_i, &nxt)) {
                            all_int = false;
                            sf = (double)si + (double)jobs[c].sum_i;
                        } else {
                            si = nxt;
                        }
                    } else {
                        if (all_int) { sf = (double)si; all_int = false; }
                        sf += jobs[c].sum_all_int ? (double)jobs[c].sum_i : jobs[c].sum_f;
                    }
                }
                *out = all_int ? rush_val_int(&vm->heap, si, &oom) : rush_val_float(sf);
                break;
            }
            case PAR_OP_COUNT: {
                int64_t cnt = 0;
                for (size_t c = 0; c < n_chunks; c++) cnt += jobs[c].count_out;
                *out = rush_val_int(&vm->heap, cnt, &oom);
                break;
            }
            case PAR_OP_FOLD: {
                RushVal acc = rush_val_deep_clone(&vm->heap, jobs[0].out_val, &oom);
                for (size_t c = 1; c < n_chunks && !oom && ok; c++) {
                    RushVal rhs = rush_val_deep_clone(&vm->heap, jobs[c].out_val, &oom);
                    if (oom) break;
                    RushVal args2[2] = {acc, rhs};
                    if (!rush_vm_invoke_callable(vm, op_fn, args2, 2, &acc, s, e)) {
                        ok = false;
                        break;
                    }
                }
                *out = acc;
                break;
            }
            case PAR_OP_MAP: {
                RushVal nl = rush_make_list(&vm->heap, NULL, 0, &oom);
                if (!oom) {
                    RushObjList *dst_l = (RushObjList *)rush_as_obj(nl);
                    for (size_t c = 0; c < n_chunks && !oom; c++) {
                        const RushObjList *pl = (const RushObjList *)rush_as_obj(jobs[c].out_val);
                        for (size_t k = 0; k < pl->len && !oom; k++) {
                            RushVal cv = rush_val_deep_clone(&vm->heap, pl->items[k], &oom);
                            if (!oom) rush_list_push(&vm->heap, dst_l, cv, &oom);
                        }
                    }
                }
                *out = nl;
                break;
            }
            case PAR_OP_FOR:
                *out = RUSH_VAL_NULL;
                break;
        }
    }

    for (size_t c = 0; c < n_chunks; c++) {
        rush_heap_destroy(&jobs[c].res_heap);
    }
    if (!ok) return false;
    return vm_check_oom(vm, oom, s, e);
}

static bool eval_builtin(RushVm *vm, RushBuiltinId bid, const RushVal *args, size_t argc, RushVal *out, uint32_t s, uint32_t e) {
    bool oom = false;
    switch (bid) {
        case BUILTIN_SIN:
        case BUILTIN_COS:
        case BUILTIN_SQRT:
        case BUILTIN_ABS:
        case BUILTIN_FLOOR:
        case BUILTIN_CEIL:
        case BUILTIN_ROUND:
        case BUILTIN_DEG:
        case BUILTIN_RAD: {
            if (argc != 1) return rush_vm_err(vm, s, e, "Expected 1 argument");
            double x;
            if (!rush_read_number(args[0], &x)) return rush_vm_err(vm, s, e, "Expected number");
            double r = 0.0;
            if (bid == BUILTIN_SIN) r = sin(x);
            else if (bid == BUILTIN_COS) r = cos(x);
            else if (bid == BUILTIN_SQRT) {
                if (x < 0.0) return rush_vm_err(vm, s, e, "sqrt requires non-negative number");
                r = sqrt(x);
            } else if (bid == BUILTIN_ABS) r = fabs(x);
            else if (bid == BUILTIN_FLOOR) r = floor(x);
            else if (bid == BUILTIN_CEIL) r = ceil(x);
            else if (bid == BUILTIN_ROUND) r = round(x);
            else if (bid == BUILTIN_DEG) r = x * (K_PI / 180.0);
            else r = x * (180.0 / K_PI);
            *out = rush_val_float(r);
            return true;
        }
        case BUILTIN_POW:
        case BUILTIN_MIN:
        case BUILTIN_MAX: {
            if (argc != 2) return rush_vm_err(vm, s, e, "Expected 2 arguments");
            double a, b;
            if (!rush_read_number(args[0], &a) || !rush_read_number(args[1], &b)) {
                return rush_vm_err(vm, s, e, "Expected numeric arguments");
            }
            double r = bid == BUILTIN_POW ? pow(a, b) : bid == BUILTIN_MIN ? fmin(a, b) : fmax(a, b);
            *out = rush_val_float(r);
            return true;
        }
        case BUILTIN_CLAMP: {
            if (argc != 3) return rush_vm_err(vm, s, e, "clamp expects 3 arguments");
            if (rush_is_obj_kind(args[0], OBJ_VEC) && rush_is_obj_kind(args[1], OBJ_VEC) &&
                rush_is_obj_kind(args[2], OBJ_VEC)) {
                RushVec a = ((RushObjVec *)rush_as_obj(args[0]))->vec;
                RushVec lo = ((RushObjVec *)rush_as_obj(args[1]))->vec;
                RushVec hi = ((RushObjVec *)rush_as_obj(args[2]))->vec;
                if (a.dim != lo.dim || a.dim != hi.dim) return rush_vm_err(vm, s, e, "Vector dimension mismatch");
                *out = rush_make_vec(&vm->heap, rush_simd_vec_clamp(a, lo, hi), &oom);
                return vm_check_oom(vm, oom, s, e);
            }
            double x, lo, hi;
            if (!rush_read_number(args[0], &x) || !rush_read_number(args[1], &lo) || !rush_read_number(args[2], &hi)) {
                return rush_vm_err(vm, s, e, "clamp expects numeric arguments");
            }
            *out = rush_val_float(fmin(fmax(x, lo), hi));
            return true;
        }
        case BUILTIN_LERP: {
            if (argc != 3) return rush_vm_err(vm, s, e, "lerp expects 3 arguments");
            double t;
            if (!rush_read_number(args[2], &t)) return rush_vm_err(vm, s, e, "lerp t must be number");
            if (rush_is_obj_kind(args[0], OBJ_VEC) && rush_is_obj_kind(args[1], OBJ_VEC)) {
                RushVec a = ((RushObjVec *)rush_as_obj(args[0]))->vec;
                RushVec b = ((RushObjVec *)rush_as_obj(args[1]))->vec;
                if (a.dim != b.dim) return rush_vm_err(vm, s, e, "Vector dimension mismatch");
                RushVec rv = rush_simd_vec_lerp(a, b, t);
                if (!rush_vec_is_finite(rv)) return rush_vm_err(vm, s, e, "Non-finite vector result");
                *out = rush_make_vec(&vm->heap, rv, &oom);
                return vm_check_oom(vm, oom, s, e);
            }
            double a, b;
            if (!rush_read_number(args[0], &a) || !rush_read_number(args[1], &b)) {
                return rush_vm_err(vm, s, e, "lerp expects numbers or vectors");
            }
            *out = rush_val_float(fma(b - a, t, a));
            return true;
        }
        case BUILTIN_SMOOTHSTEP: {
            if (argc != 3) return rush_vm_err(vm, s, e, "smoothstep expects 3 arguments");
            double e0, e1, x;
            if (!rush_read_number(args[0], &e0) || !rush_read_number(args[1], &e1) || !rush_read_number(args[2], &x)) {
                return rush_vm_err(vm, s, e, "smoothstep expects numbers");
            }
            if (e0 == e1) return rush_vm_err(vm, s, e, "smoothstep edges must differ");
            double t = fmin(fmax((x - e0) / (e1 - e0), 0.0), 1.0);
            *out = rush_val_float(t * t * (3.0 - 2.0 * t));
            return true;
        }
        case BUILTIN_VEC2:
        case BUILTIN_VEC3:
        case BUILTIN_VEC4: {
            size_t dim = bid == BUILTIN_VEC2 ? 2 : bid == BUILTIN_VEC3 ? 3 : 4;
            if (argc != dim) return rush_vm_err(vm, s, e, "Wrong vector constructor arity");
            double c[4] = {0};
            for (size_t i = 0; i < dim; i++) {
                if (!rush_read_number(args[i], &c[i]) || !isfinite(c[i])) {
                    return rush_vm_err(vm, s, e, "Vector components must be finite numbers");
                }
            }
            RushVec rv = dim == 2 ? rush_vec2(c[0], c[1])
                       : dim == 3 ? rush_vec3(c[0], c[1], c[2])
                                  : rush_vec4(c[0], c[1], c[2], c[3]);
            *out = rush_make_vec(&vm->heap, rv, &oom);
            return vm_check_oom(vm, oom, s, e);
        }
        case BUILTIN_DOT: {
            if (argc != 2 || !rush_is_obj_kind(args[0], OBJ_VEC) || !rush_is_obj_kind(args[1], OBJ_VEC)) {
                return rush_vm_err(vm, s, e, "dot expects two vectors");
            }
            RushVec a = ((RushObjVec *)rush_as_obj(args[0]))->vec;
            RushVec b = ((RushObjVec *)rush_as_obj(args[1]))->vec;
            if (a.dim != b.dim) return rush_vm_err(vm, s, e, "Vector dimension mismatch");
            *out = rush_val_float(rush_simd_vec_dot(a, b));
            return true;
        }
        case BUILTIN_CROSS: {
            if (argc != 2 || !rush_is_obj_kind(args[0], OBJ_VEC) || !rush_is_obj_kind(args[1], OBJ_VEC)) {
                return rush_vm_err(vm, s, e, "cross expects two vec3 values");
            }
            RushVec a = ((RushObjVec *)rush_as_obj(args[0]))->vec;
            RushVec b = ((RushObjVec *)rush_as_obj(args[1]))->vec;
            if (a.dim != 3 || b.dim != 3) return rush_vm_err(vm, s, e, "cross expects vec3");
            *out = rush_make_vec(&vm->heap, rush_simd_vec_cross(a, b), &oom);
            return vm_check_oom(vm, oom, s, e);
        }
        case BUILTIN_LENGTH: {
            if (argc != 1 || !rush_is_obj_kind(args[0], OBJ_VEC)) {
                return rush_vm_err(vm, s, e, "length expects a vector");
            }
            RushVec a = ((RushObjVec *)rush_as_obj(args[0]))->vec;
            *out = rush_val_float(rush_simd_vec_length(a));
            return true;
        }
        case BUILTIN_NORMALIZE: {
            if (argc != 1 || !rush_is_obj_kind(args[0], OBJ_VEC)) {
                return rush_vm_err(vm, s, e, "normalize expects a vector");
            }
            RushVec a = ((RushObjVec *)rush_as_obj(args[0]))->vec;
            *out = rush_make_vec(&vm->heap, rush_simd_vec_normalize(a), &oom);
            return vm_check_oom(vm, oom, s, e);
        }
        case BUILTIN_TRANSLATION:
        case BUILTIN_SCALING: {
            if (argc != 1 || !rush_is_obj_kind(args[0], OBJ_VEC)) {
                return rush_vm_err(vm, s, e, "Expected vec3");
            }
            RushVec v = ((RushObjVec *)rush_as_obj(args[0]))->vec;
            RushMat4 m = (bid == BUILTIN_TRANSLATION) ? rush_mat4_translation(v) : rush_mat4_scale(v);
            *out = rush_make_mat4(&vm->heap, m, &oom);
            return vm_check_oom(vm, oom, s, e);
        }
        case BUILTIN_ROT_X:
        case BUILTIN_ROT_Y:
        case BUILTIN_ROT_Z: {
            if (argc != 1) return rush_vm_err(vm, s, e, "Expected angle in radians");
            double r;
            if (!rush_read_number(args[0], &r)) return rush_vm_err(vm, s, e, "Expected number");
            RushMat4 m = bid == BUILTIN_ROT_X ? rush_mat4_rot_x(r)
                       : bid == BUILTIN_ROT_Y ? rush_mat4_rot_y(r) : rush_mat4_rot_z(r);
            *out = rush_make_mat4(&vm->heap, m, &oom);
            return vm_check_oom(vm, oom, s, e);
        }
        case BUILTIN_TRANSFORM_POINT:
        case BUILTIN_TRANSFORM_VEC: {
            if (argc != 2 || !rush_is_obj_kind(args[0], OBJ_MAT4) || !rush_is_obj_kind(args[1], OBJ_VEC)) {
                return rush_vm_err(vm, s, e, "Expected (mat4, vec3)");
            }
            const RushMat4 *m = &((RushObjMat4 *)rush_as_obj(args[0]))->mat;
            RushVec v = ((RushObjVec *)rush_as_obj(args[1]))->vec;
            RushVec rv = (bid == BUILTIN_TRANSFORM_POINT)
                ? rush_simd_mat4_transform_point(m, v)
                : rush_simd_mat4_transform_vec(m, v);
            *out = rush_make_vec(&vm->heap, rv, &oom);
            return vm_check_oom(vm, oom, s, e);
        }
        case BUILTIN_INT: {
            if (argc != 1) return rush_vm_err(vm, s, e, "int expects 1 argument");
            int64_t iv;
            if (rush_as_exact_i64(args[0], &iv)) {
                *out = rush_val_int(&vm->heap, iv, &oom);
                return vm_check_oom(vm, oom, s, e);
            }
            if (rush_is_float(args[0])) {
                double d = rush_as_float(args[0]);
                if (!isfinite(d) || d < -9223372036854775808.0 || d >= 9223372036854775808.0) {
                    return rush_vm_err(vm, s, e, "Cannot convert non-finite or out-of-range float to int");
                }
                *out = rush_val_int(&vm->heap, (int64_t)trunc(d), &oom);
                return vm_check_oom(vm, oom, s, e);
            }
            return rush_vm_err(vm, s, e, "int expects numeric value");
        }
        case BUILTIN_FLOAT: {
            if (argc != 1) return rush_vm_err(vm, s, e, "float expects 1 argument");
            double d;
            if (!rush_read_number(args[0], &d)) return rush_vm_err(vm, s, e, "float expects number");
            *out = rush_val_float(d);
            return true;
        }
        case BUILTIN_STR: {
            if (argc != 1) return rush_vm_err(vm, s, e, "str expects 1 argument");
            char *fmt = rush_format_val(args[0]);
            *out = rush_make_str(&vm->heap, fmt, strlen(fmt), &oom);
            free(fmt);
            return vm_check_oom(vm, oom, s, e);
        }
        case BUILTIN_BOOL:
            if (argc != 1 || !rush_is_bool(args[0])) return rush_vm_err(vm, s, e, "bool expects boolean");
            *out = args[0];
            return true;
        case BUILTIN_TYPEOF: {
            if (argc != 1) return rush_vm_err(vm, s, e, "typeof expects 1 argument");
            const char *tn = "unknown";
            RushVal v = args[0];
            if (rush_is_null(v)) tn = "null";
            else if (rush_is_bool(v)) tn = "bool";
            else if (rush_is_int(v)) tn = "int";
            else if (rush_is_float(v)) tn = "number";
            else if (rush_is_obj(v)) {
                switch ((RushObjKind)rush_as_obj(v)->kind) {
                    case OBJ_STR: tn = "str"; break;
                    case OBJ_VEC: {
                        uint32_t d = ((RushObjVec *)rush_as_obj(v))->vec.dim;
                        tn = d == 2 ? "vec2" : d == 3 ? "vec3" : "vec4";
                        break;
                    }
                    case OBJ_MAT4: tn = "mat4"; break;
                    case OBJ_LIST: tn = "list"; break;
                    case OBJ_TUPLE: tn = "tuple"; break;
                    case OBJ_RECORD: tn = "record"; break;
                    case OBJ_STRUCT: tn = ((RushObjStruct *)rush_as_obj(v))->type_name; break;
                    case OBJ_VARIANT: tn = "variant"; break;
                    case OBJ_CLOSURE: tn = "fn"; break;
                    case OBJ_SEQ: tn = "sequence"; break;
                    case OBJ_ARENA: tn = "arena"; break;
                    case OBJ_TASK: tn = "task"; break;
                    case OBJ_CHANNEL: tn = "channel"; break;
                    default: break;
                }
            }
            *out = rush_make_str(&vm->heap, tn, strlen(tn), &oom);
            return vm_check_oom(vm, oom, s, e);
        }
        case BUILTIN_LEN: {
            if (argc != 1) return rush_vm_err(vm, s, e, "len expects 1 argument");
            RushVal v = args[0];
            size_t n = 0;
            if (rush_is_obj_kind(v, OBJ_STR)) {
                RushObjStr *st = (RushObjStr *)rush_as_obj(v);
                n = rush_utf8_scalar_len(st->data, st->len);
            } else if (rush_is_obj_kind(v, OBJ_LIST)) {
                n = ((RushObjList *)rush_as_obj(v))->len;
            } else if (rush_is_obj_kind(v, OBJ_TUPLE)) {
                n = ((RushObjTuple *)rush_as_obj(v))->len;
            } else if (rush_is_obj_kind(v, OBJ_RECORD)) {
                n = ((RushObjRecord *)rush_as_obj(v))->len;
            } else {
                return rush_vm_err(vm, s, e, "len requires collection or string");
            }
            *out = rush_val_float((double)n);
            return true;
        }
        case BUILTIN_GET: {
            if (argc != 2) return rush_vm_err(vm, s, e, "get expects 2 arguments");
            RushVal c = args[0], key = args[1];
            if (rush_is_obj_kind(c, OBJ_RECORD) && rush_is_obj_kind(key, OBJ_STR)) {
                RushVal fv = RUSH_VAL_NULL;
                if (rush_record_get((RushObjRecord *)rush_as_obj(c), ((RushObjStr *)rush_as_obj(key))->data, &fv)) {
                    *out = rush_make_variant(&vm->heap, "Some", &fv, 1, &oom);
                } else {
                    *out = rush_make_variant(&vm->heap, "None", NULL, 0, &oom);
                }
                return vm_check_oom(vm, oom, s, e);
            }
            int64_t idx;
            if (!rush_as_exact_i64(key, &idx)) return rush_vm_err(vm, s, e, "Invalid key for get");
            if (rush_is_obj_kind(c, OBJ_LIST)) {
                RushObjList *l = (RushObjList *)rush_as_obj(c);
                if (idx >= 0 && (size_t)idx < l->len) {
                    *out = rush_make_variant(&vm->heap, "Some", &l->items[idx], 1, &oom);
                } else {
                    *out = rush_make_variant(&vm->heap, "None", NULL, 0, &oom);
                }
                return vm_check_oom(vm, oom, s, e);
            }
            if (rush_is_obj_kind(c, OBJ_TUPLE)) {
                RushObjTuple *t = (RushObjTuple *)rush_as_obj(c);
                if (idx >= 0 && (size_t)idx < t->len) {
                    *out = rush_make_variant(&vm->heap, "Some", &t->items[idx], 1, &oom);
                } else {
                    *out = rush_make_variant(&vm->heap, "None", NULL, 0, &oom);
                }
                return vm_check_oom(vm, oom, s, e);
            }
            return rush_vm_err(vm, s, e, "get unsupported on value");
        }
        case BUILTIN_PUSH: {
            if (argc != 2 || !rush_is_obj_kind(args[0], OBJ_LIST)) {
                return rush_vm_err(vm, s, e, "push expects (list, value)");
            }
            RushObjList *src = (RushObjList *)rush_as_obj(args[0]);
            RushVal nl = rush_make_list(&vm->heap, src->items, src->len, &oom);
            if (!vm_check_oom(vm, oom, s, e)) return false;
            rush_list_push(&vm->heap, (RushObjList *)rush_as_obj(nl), args[1], &oom);
            *out = nl;
            return vm_check_oom(vm, oom, s, e);
        }
        case BUILTIN_POP: {
            if (argc != 1 || !rush_is_obj_kind(args[0], OBJ_LIST)) {
                return rush_vm_err(vm, s, e, "pop expects list");
            }
            RushObjList *src = (RushObjList *)rush_as_obj(args[0]);
            size_t n = src->len > 0 ? src->len - 1 : 0;
            *out = rush_make_list(&vm->heap, src->items, n, &oom);
            return vm_check_oom(vm, oom, s, e);
        }
        case BUILTIN_SLICE: {
            if (argc != 3 || !rush_is_obj_kind(args[0], OBJ_LIST)) {
                return rush_vm_err(vm, s, e, "slice expects (list, start, end)");
            }
            RushObjList *src = (RushObjList *)rush_as_obj(args[0]);
            int64_t a, b;
            if (!rush_as_exact_i64(args[1], &a) || !rush_as_exact_i64(args[2], &b)) {
                return rush_vm_err(vm, s, e, "slice indices must be ints");
            }
            if (a < 0) a = 0;
            if (b > (int64_t)src->len) b = (int64_t)src->len;
            size_t cnt = b > a ? (size_t)(b - a) : 0;
            *out = rush_make_list(&vm->heap, cnt ? src->items + a : NULL, cnt, &oom);
            return vm_check_oom(vm, oom, s, e);
        }
        case BUILTIN_KEYS:
        case BUILTIN_VALUES: {
            if (argc != 1 || !rush_is_obj_kind(args[0], OBJ_RECORD)) {
                return rush_vm_err(vm, s, e, "Expected record");
            }
            RushObjRecord *r = (RushObjRecord *)rush_as_obj(args[0]);
            RushVal nl = rush_make_list(&vm->heap, NULL, 0, &oom);
            if (!vm_check_oom(vm, oom, s, e)) return false;
            RushObjList *dst = (RushObjList *)rush_as_obj(nl);
            for (size_t i = 0; i < r->len; i++) {
                RushVal item = (bid == BUILTIN_KEYS)
                    ? rush_make_str(&vm->heap, r->entries[i].key, strlen(r->entries[i].key), &oom)
                    : r->entries[i].val;
                rush_list_push(&vm->heap, dst, item, &oom);
                if (!vm_check_oom(vm, oom, s, e)) return false;
            }
            *out = nl;
            return true;
        }
        case BUILTIN_RANGE:
        case BUILTIN_RANGE_ITER: {
            if (argc < 2 || argc > 3) return rush_vm_err(vm, s, e, "range expects 2 or 3 arguments");
            double start, end, step = 1.0;
            if (!rush_read_number(args[0], &start) || !rush_read_number(args[1], &end) ||
                (argc == 3 && !rush_read_number(args[2], &step))) {
                return rush_vm_err(vm, s, e, "range bounds must be numbers");
            }
            if (argc == 2 && start > end) step = 1.0;
            bool fwd = false;
            if (!check_range_bounds(vm, start, end, step, &fwd, s, e)) return false;
            if (bid == BUILTIN_RANGE_ITER) {
                RushObjSeq proto = {
                    .seq_kind = SEQ_RANGE,
                    .start = start,
                    .end = end,
                    .step = step,
                };
                *out = rush_make_seq(&vm->heap, proto, &oom);
                return vm_check_oom(vm, oom, s, e);
            }
            RushVal nl = rush_make_list(&vm->heap, NULL, 0, &oom);
            if (!vm_check_oom(vm, oom, s, e)) return false;
            RushObjList *dst = (RushObjList *)rush_as_obj(nl);
            double cur = start;
            while (fwd ? (cur < end) : (cur > end)) {
                if (vm->steps_left == 0) return rush_vm_err(vm, s, e, "Step budget exceeded");
                vm->steps_left--;
                rush_list_push(&vm->heap, dst, rush_val_float(cur), &oom);
                if (!vm_check_oom(vm, oom, s, e)) return false;
                double nxt = cur + step;
                if (nxt == cur) return rush_vm_err(vm, s, e, "Range cannot advance finitely");
                cur = nxt;
            }
            *out = nl;
            return true;
        }
        case BUILTIN_MAP:
        case BUILTIN_FILTER:
        case BUILTIN_FLAT_MAP: {
            if (argc != 2) return rush_vm_err(vm, s, e, "Expected 2 arguments");
            RushSeqKind sk = bid == BUILTIN_MAP    ? SEQ_MAP
                           : bid == BUILTIN_FILTER ? SEQ_FILTER : SEQ_FLAT_MAP;
            RushObjSeq proto = {.seq_kind = sk, .inner = args[0], .fn_val = args[1]};
            *out = rush_make_seq(&vm->heap, proto, &oom);
            return vm_check_oom(vm, oom, s, e);
        }
        case BUILTIN_TAKE:
        case BUILTIN_SKIP: {
            if (argc != 2) return rush_vm_err(vm, s, e, "Expected 2 arguments");
            int64_t cnt;
            if (!rush_as_exact_i64(args[1], &cnt) || cnt < 0) {
                return rush_vm_err(vm, s, e, "Count must be non-negative integer");
            }
            RushObjSeq proto = {
                .seq_kind = (bid == BUILTIN_TAKE) ? SEQ_TAKE : SEQ_SKIP,
                .inner = args[0],
                .count_param = (size_t)cnt,
            };
            *out = rush_make_seq(&vm->heap, proto, &oom);
            return vm_check_oom(vm, oom, s, e);
        }
        case BUILTIN_ZIP: {
            if (argc != 2) return rush_vm_err(vm, s, e, "zip expects 2 arguments");
            RushObjSeq proto = {.seq_kind = SEQ_ZIP, .inner = args[0], .other = args[1]};
            *out = rush_make_seq(&vm->heap, proto, &oom);
            return vm_check_oom(vm, oom, s, e);
        }
        case BUILTIN_TO_LIST: {
            if (argc != 1) return rush_vm_err(vm, s, e, "toList expects 1 argument");
            RushVal nl = rush_make_list(&vm->heap, NULL, 0, &oom);
            if (!vm_check_oom(vm, oom, s, e)) return false;
            CollectEnv env = {.dst = (RushObjList *)rush_as_obj(nl)};
            bool stop = false;
            if (!iter_seq(vm, args[0], collect_emit, &env, &stop, s, e)) return false;
            *out = nl;
            return true;
        }
        case BUILTIN_FOLD: {
            if (argc != 3) return rush_vm_err(vm, s, e, "fold expects (seq, init, fn)");
            /* Direct fast loop for range_iter | [map|filter] | fold without sequence wrapper overhead! */
            FoldEnv env = {.acc = args[1], .fn = args[2]};
            bool stop = false;
            if (!iter_seq(vm, args[0], fold_emit, &env, &stop, s, e)) return false;
            *out = env.acc;
            return true;
        }
        case BUILTIN_SUM: {
            if (argc != 1) return rush_vm_err(vm, s, e, "sum expects 1 argument");
            SumEnv env = {.acc_f = 0.0, .acc_i = 0, .all_int = true};
            bool stop = false;
            if (!iter_seq(vm, args[0], sum_emit, &env, &stop, s, e)) return false;
            if (env.all_int) {
                *out = rush_val_int(&vm->heap, env.acc_i, &oom);
                return vm_check_oom(vm, oom, s, e);
            }
            *out = rush_val_float(env.acc_f);
            return true;
        }
        case BUILTIN_COUNT: {
            if (argc != 1) return rush_vm_err(vm, s, e, "count expects 1 argument");
            CountEnv env = {.count = 0};
            bool stop = false;
            if (!iter_seq(vm, args[0], count_emit, &env, &stop, s, e)) return false;
            *out = rush_val_int(&vm->heap, env.count, &oom);
            return vm_check_oom(vm, oom, s, e);
        }
        case BUILTIN_ALL:
        case BUILTIN_ANY: {
            if (argc != 2) return rush_vm_err(vm, s, e, "Expected (seq, pred)");
            PredQuantEnv env = {
                .fn = args[1],
                .is_all = (bid == BUILTIN_ALL),
                .result = (bid == BUILTIN_ALL),
            };
            bool stop = false;
            if (!iter_seq(vm, args[0], quant_emit, &env, &stop, s, e)) return false;
            *out = rush_val_bool(env.result);
            return true;
        }
        case BUILTIN_SOME:
            if (argc != 1) return rush_vm_err(vm, s, e, "Some expects 1 argument");
            *out = rush_make_variant(&vm->heap, "Some", args, 1, &oom);
            return vm_check_oom(vm, oom, s, e);
        case BUILTIN_NONE:
            if (argc != 0) return rush_vm_err(vm, s, e, "None expects 0 arguments");
            *out = rush_make_variant(&vm->heap, "None", NULL, 0, &oom);
            return vm_check_oom(vm, oom, s, e);
        case BUILTIN_OK:
            if (argc != 1) return rush_vm_err(vm, s, e, "Ok expects 1 argument");
            *out = rush_make_variant(&vm->heap, "Ok", args, 1, &oom);
            return vm_check_oom(vm, oom, s, e);
        case BUILTIN_ERR:
            if (argc != 1) return rush_vm_err(vm, s, e, "Err expects 1 argument");
            *out = rush_make_variant(&vm->heap, "Err", args, 1, &oom);
            return vm_check_oom(vm, oom, s, e);
        case BUILTIN_ASSERT: {
            if (argc < 1 || argc > 2) return rush_vm_err(vm, s, e, "assert expects 1 or 2 arguments");
            if (!rush_is_bool(args[0])) return rush_vm_err(vm, s, e, "Condition must be boolean");
            if (!rush_as_bool(args[0])) {
                if (argc == 2 && rush_is_obj_kind(args[1], OBJ_STR)) {
                    return rush_vm_err(vm, s, e, ((RushObjStr *)rush_as_obj(args[1]))->data);
                }
                return rush_vm_err(vm, s, e, "Assertion failed");
            }
            *out = RUSH_VAL_NULL;
            return true;
        }
        case BUILTIN_PRINT: {
            for (size_t i = 0; i < argc; i++) {
                char *str = rush_format_val(args[i]);
                if (i > 0) putchar(' ');
                fputs(str, stdout);
                free(str);
            }
            putchar('\n');
            *out = RUSH_VAL_NULL;
            return true;
        }
        case BUILTIN_ARENA: {
            if (argc != 4 || !rush_is_obj_kind(args[0], OBJ_STR)) {
                return rush_vm_err(vm, s, e, "arena expects (name, capacity, persistent, allow_escape)");
            }
            int64_t cap;
            if (!rush_as_exact_i64(args[1], &cap) || cap < 0) {
                return rush_vm_err(vm, s, e, "arena capacity must be non-negative int");
            }
            if (!rush_is_bool(args[2]) || !rush_is_bool(args[3])) {
                return rush_vm_err(vm, s, e, "arena flags must be boolean");
            }
            const char *aname = ((RushObjStr *)rush_as_obj(args[0]))->data;
            *out = rush_make_arena(&vm->heap, aname, (size_t)cap, rush_as_bool(args[2]), rush_as_bool(args[3]), &oom);
            return vm_check_oom(vm, oom, s, e);
        }
        case BUILTIN_ARENA_RUN: {
            if (argc != 2 || !rush_is_obj_kind(args[0], OBJ_ARENA)) {
                return rush_vm_err(vm, s, e, "arena_run expects (arena, fn)");
            }
            RushObjArena *ar = (RushObjArena *)rush_as_obj(args[0]);
            size_t prev_depth = vm->arena_depth;
            size_t prev_used = vm->arena_cells_used;
            size_t prev_max = vm->arena_cells_max;
            vm->arena_depth = prev_depth + 1;
            vm->arena_cells_used = 0;
            vm->arena_cells_max = ar->max_cells;
            bool ok = rush_vm_invoke_callable(vm, args[1], NULL, 0, out, s, e);
            vm->arena_depth = prev_depth;
            vm->arena_cells_used = prev_used;
            vm->arena_cells_max = prev_max;
            return ok;
        }
        case BUILTIN_POPCNT:
        case BUILTIN_CLZ:
        case BUILTIN_CTZ: {
            if (argc != 1) return rush_vm_err(vm, s, e, "Expected 1 integer argument");
            int64_t iv;
            if (!rush_as_exact_i64(args[0], &iv)) return rush_vm_err(vm, s, e, "Expected integer");
            uint64_t u = (uint64_t)iv;
            uint32_t r = bid == BUILTIN_POPCNT ? rush_hw_popcnt64(u)
                       : bid == BUILTIN_CLZ    ? rush_hw_clz64(u)
                                               : rush_hw_ctz64(u);
            *out = rush_val_int(&vm->heap, (int64_t)r, &oom);
            return vm_check_oom(vm, oom, s, e);
        }
        case BUILTIN_BIT_AND:
        case BUILTIN_BIT_OR:
        case BUILTIN_BIT_XOR:
        case BUILTIN_BIT_SHL:
        case BUILTIN_BIT_SHR: {
            if (argc != 2) return rush_vm_err(vm, s, e, "Expected 2 integer arguments");
            RushOpcode bop = bid == BUILTIN_BIT_AND ? OP_BIT_AND
                           : bid == BUILTIN_BIT_OR  ? OP_BIT_OR
                           : bid == BUILTIN_BIT_XOR ? OP_BIT_XOR
                           : bid == BUILTIN_BIT_SHL ? OP_SHL : OP_SHR;
            return eval_binop(vm, (uint8_t)bop, args[0], args[1], out, s, e);
        }
        case BUILTIN_BIT_NOT: {
            if (argc != 1) return rush_vm_err(vm, s, e, "Expected 1 integer argument");
            int64_t iv;
            if (!rush_as_exact_i64(args[0], &iv)) return rush_vm_err(vm, s, e, "Bitwise operations require integer operands");
            *out = rush_val_int(&vm->heap, ~iv, &oom);
            return vm_check_oom(vm, oom, s, e);
        }
        case BUILTIN_TASK_ALL: {
            if (argc != 1 || !rush_is_obj_kind(args[0], OBJ_LIST)) {
                return rush_vm_err(vm, s, e, "task_all expects a list of tasks");
            }
            const RushObjList *l = (const RushObjList *)rush_as_obj(args[0]);
            for (size_t i = 0; i < l->len; i++) {
                if (!rush_is_obj_kind(l->items[i], OBJ_TASK)) {
                    return rush_vm_err(vm, s, e, "task_all elements must be tasks");
                }
            }
            RushVal nl = rush_make_list(&vm->heap, NULL, l->len, &oom);
            if (!vm_check_oom(vm, oom, s, e)) return false;
            RushObjList *out_l = (RushObjList *)rush_as_obj(nl);
            if (l->len == 0) {
                *out = nl;
                return true;
            }
            uint32_t spin = 0;
            for (;;) {
                size_t done_cnt = 0;
                for (size_t i = 0; i < l->len; i++) {
                    RushVmTask *t = ((RushObjTask *)rush_as_obj(l->items[i]))->task;
                    uint32_t st = atomic_load_explicit(&t->state, memory_order_acquire);
                    if (st == 2u) {
                        for (size_t j = 0; j < l->len; j++) {
                            RushVmTask *tj = ((RushObjTask *)rush_as_obj(l->items[j]))->task;
                            atomic_store_explicit(&tj->cancel_flag, true, memory_order_release);
                        }
                        uint32_t drain_spin = 0;
                        for (size_t j = 0; j < l->len; j++) {
                            RushVmTask *tj = ((RushObjTask *)rush_as_obj(l->items[j]))->task;
                            while (atomic_load_explicit(&tj->state, memory_order_acquire) == 0u) {
                                if (!atomic_exchange_explicit(&tj->claimed, true, memory_order_acq_rel)) {
                                    vm_task_run_body(tj);
                                    break;
                                }
                                rush_cpu_relax();
                                if ((++drain_spin & 63u) == 0u) sched_yield();
                            }
                        }
                        return rush_vm_err(vm, t->err_start ? t->err_start : s,
                                           t->err_end ? t->err_end : e, t->error_msg);
                    }
                    if (st == 1u) done_cnt++;
                }
                if (done_cnt == l->len) break;
                if (vm_should_cancel(vm)) {
                    for (size_t j = 0; j < l->len; j++) {
                        RushVmTask *tj = ((RushObjTask *)rush_as_obj(l->items[j]))->task;
                        atomic_store_explicit(&tj->cancel_flag, true, memory_order_release);
                    }
                    return rush_vm_err(vm, s, e, "Execution cancelled");
                }
                bool helped = false;
                for (size_t i = 0; i < l->len; i++) {
                    RushVmTask *tj = ((RushObjTask *)rush_as_obj(l->items[i]))->task;
                    if (atomic_load_explicit(&tj->state, memory_order_acquire) == 0u &&
                        !atomic_exchange_explicit(&tj->claimed, true, memory_order_acq_rel)) {
                        vm_task_run_body(tj);
                        helped = true;
                        break;
                    }
                }
                if (!helped) {
                    rush_cpu_relax();
                    if ((++spin & 63u) == 0u) sched_yield();
                }
            }
            for (size_t i = 0; i < l->len; i++) {
                RushVmTask *t = ((RushObjTask *)rush_as_obj(l->items[i]))->task;
                out_l->items[i] = rush_val_deep_clone(&vm->heap, t->res_val, &oom);
                if (!vm_check_oom(vm, oom, s, e)) return false;
            }
            *out = nl;
            return true;
        }
        case BUILTIN_TASK_RACE: {
            if (argc != 1 || !rush_is_obj_kind(args[0], OBJ_LIST)) {
                return rush_vm_err(vm, s, e, "task_race expects a non-empty list of tasks");
            }
            const RushObjList *l = (const RushObjList *)rush_as_obj(args[0]);
            if (l->len == 0) return rush_vm_err(vm, s, e, "task_race requires at least one task");
            for (size_t i = 0; i < l->len; i++) {
                if (!rush_is_obj_kind(l->items[i], OBJ_TASK)) {
                    return rush_vm_err(vm, s, e, "task_race elements must be tasks");
                }
            }
            size_t winner = l->len;
            uint32_t spin = 0;
            for (;;) {
                for (size_t i = 0; i < l->len; i++) {
                    RushVmTask *t = ((RushObjTask *)rush_as_obj(l->items[i]))->task;
                    if (atomic_load_explicit(&t->state, memory_order_acquire) != 0u) {
                        winner = i;
                        break;
                    }
                }
                if (winner < l->len) break;
                if (vm_should_cancel(vm)) {
                    for (size_t j = 0; j < l->len; j++) {
                        RushVmTask *tj = ((RushObjTask *)rush_as_obj(l->items[j]))->task;
                        atomic_store_explicit(&tj->cancel_flag, true, memory_order_release);
                    }
                    return rush_vm_err(vm, s, e, "Execution cancelled");
                }
                rush_cpu_relax();
                if ((++spin & 63u) == 0u) sched_yield();
            }
            for (size_t j = 0; j < l->len; j++) {
                if (j != winner) {
                    RushVmTask *tj = ((RushObjTask *)rush_as_obj(l->items[j]))->task;
                    atomic_store_explicit(&tj->cancel_flag, true, memory_order_release);
                }
            }
            RushVmTask *wt = ((RushObjTask *)rush_as_obj(l->items[winner]))->task;
            if (atomic_load_explicit(&wt->state, memory_order_acquire) == 2u) {
                return rush_vm_err(vm, wt->err_start ? wt->err_start : s,
                                   wt->err_end ? wt->err_end : e, wt->error_msg);
            }
            *out = rush_val_deep_clone(&vm->heap, wt->res_val, &oom);
            return vm_check_oom(vm, oom, s, e);
        }
        case BUILTIN_PAR_SUM:
            if (argc != 1) return rush_vm_err(vm, s, e, "par_sum expects 1 argument");
            return eval_par_op(vm, PAR_OP_SUM, args[0], RUSH_VAL_NULL, RUSH_VAL_NULL, 0, 0, out, s, e);
        case BUILTIN_PAR_COUNT:
            if (argc != 1) return rush_vm_err(vm, s, e, "par_count expects 1 argument");
            return eval_par_op(vm, PAR_OP_COUNT, args[0], RUSH_VAL_NULL, RUSH_VAL_NULL, 0, 0, out, s, e);
        case BUILTIN_PAR_FOLD:
            if (argc != 3) return rush_vm_err(vm, s, e, "par_fold expects (seq, init, fn)");
            return eval_par_op(vm, PAR_OP_FOLD, args[0], args[2], args[1], 0, 0, out, s, e);
        case BUILTIN_PAR_MAP:
            if (argc != 2) return rush_vm_err(vm, s, e, "par_map expects (seq, fn)");
            return eval_par_op(vm, PAR_OP_MAP, args[0], args[1], RUSH_VAL_NULL, 0, 0, out, s, e);
        case BUILTIN_PAR_FOR: {
            if (argc != 3) return rush_vm_err(vm, s, e, "par_for expects (start, end, fn)");
            int64_t fs = 0, fe = 0;
            if (!rush_as_exact_i64(args[0], &fs) || !rush_as_exact_i64(args[1], &fe)) {
                return rush_vm_err(vm, s, e, "par_for bounds must be integers");
            }
            return eval_par_op(vm, PAR_OP_FOR, RUSH_VAL_NULL, args[2], RUSH_VAL_NULL, fs, fe, out, s, e);
        }
        case BUILTIN_CHAN: {
            if (argc > 1) return rush_vm_err(vm, s, e, "chan expects 0 or 1 argument");
            int64_t cap = 64;
            if (argc == 1 && (!rush_as_exact_i64(args[0], &cap) || cap < 1)) {
                return rush_vm_err(vm, s, e, "chan capacity must be >= 1");
            }
            RushChannel *ch = rush_chan_create((size_t)cap);
            *out = rush_make_channel(&vm->heap, ch, &oom);
            rush_chan_release(ch);
            return vm_check_oom(vm, oom, s, e);
        }
        case BUILTIN_SEND: {
            if (argc != 2 || !rush_is_obj_kind(args[0], OBJ_CHANNEL)) {
                return rush_vm_err(vm, s, e, "send expects (channel, value)");
            }
            RushChannel *ch = ((RushObjChannel *)rush_as_obj(args[0]))->ch;
            const _Atomic bool *gc = vm->group ? &vm->group->cancelled : NULL;
            RushChanStatus st = rush_chan_send(ch, args[1], vm->limits.cancel_flag, gc);
            if (st == RUSH_CHAN_CLOSED) return rush_vm_err(vm, s, e, "Channel is closed");
            if (st == RUSH_CHAN_CANCELLED) return rush_vm_err(vm, s, e, "Execution cancelled");
            if (st == RUSH_CHAN_OOM) return rush_vm_err(vm, s, e, "Memory limit exceeded");
            *out = RUSH_VAL_NULL;
            return true;
        }
        case BUILTIN_RECV:
        case BUILTIN_TRY_RECV: {
            if (argc != 1 || !rush_is_obj_kind(args[0], OBJ_CHANNEL)) {
                return rush_vm_err(vm, s, e, "recv expects (channel)");
            }
            RushChannel *ch = ((RushObjChannel *)rush_as_obj(args[0]))->ch;
            const _Atomic bool *gc = vm->group ? &vm->group->cancelled : NULL;
            RushVal rv = RUSH_VAL_NULL;
            RushChanStatus st = rush_chan_recv(ch, &vm->heap, &rv, vm->limits.cancel_flag, gc,
                                               bid == BUILTIN_RECV);
            if (st == RUSH_CHAN_CANCELLED) return rush_vm_err(vm, s, e, "Execution cancelled");
            if (st == RUSH_CHAN_OOM) return rush_vm_err(vm, s, e, "Memory limit exceeded");
            if (st == RUSH_CHAN_OK) {
                *out = rush_make_variant(&vm->heap, "Some", &rv, 1, &oom);
            } else {
                *out = rush_make_variant(&vm->heap, "None", NULL, 0, &oom);
            }
            return vm_check_oom(vm, oom, s, e);
        }
        case BUILTIN_CLOSE: {
            if (argc != 1 || !rush_is_obj_kind(args[0], OBJ_CHANNEL)) {
                return rush_vm_err(vm, s, e, "close expects (channel)");
            }
            RushChannel *ch = ((RushObjChannel *)rush_as_obj(args[0]))->ch;
            rush_chan_close(ch);
            *out = RUSH_VAL_NULL;
            return true;
        }
        case BUILTIN_NUM_THREADS:
            if (argc != 0) return rush_vm_err(vm, s, e, "num_threads expects 0 arguments");
            *out = rush_val_int(&vm->heap, (int64_t)rush_runtime_num_threads(), &oom);
            return vm_check_oom(vm, oom, s, e);
        case BUILTIN_COUNT_ENUM:
            break;
    }
    return rush_vm_err(vm, s, e, "Unknown builtin");
}

static bool alloc_frame_cells(RushVm *vm, const RushChunk *c, RushObjUpval ***out_cells, uint32_t s, uint32_t e) {
    if (c->local_count == 0) {
        *out_cells = NULL;
        return true;
    }
    /* Charge mutable locals inside arena_run */
    if (vm->arena_depth > 0 && c->mut_local_count > 0) {
        if (vm->arena_cells_used + c->mut_local_count > vm->arena_cells_max) {
            return rush_vm_err(vm, s, e, "Region cell budget exceeded");
        }
        vm->arena_cells_used += c->mut_local_count;
    }
    if (!c->captured_locals) {
        *out_cells = NULL;
        return true;
    }
    bool oom = false;
    RushObjUpval **cells = rush_heap_alloc_raw(&vm->heap, c->local_count * sizeof(RushObjUpval *), &oom);
    if (!vm_check_oom(vm, oom, s, e)) return false;
    *out_cells = cells;
    return true;
}

static bool vm_run_loop(RushVm *vm, size_t stop_frame_depth) {
    static const void *const dispatch[] = {
        [OP_CONST] = &&op_const,
        [OP_NULL] = &&op_null,
        [OP_TRUE] = &&op_true,
        [OP_FALSE] = &&op_false,
        [OP_POP] = &&op_pop,
        [OP_DUP] = &&op_dup,
        [OP_GET_LOCAL] = &&op_get_local,
        [OP_SET_LOCAL] = &&op_set_local,
        [OP_INIT_CELL] = &&op_init_cell,
        [OP_GET_UPVAL] = &&op_get_upval,
        [OP_SET_UPVAL] = &&op_set_upval,
        [OP_ADD_LOCAL_IMM] = &&op_add_local_imm,
        [OP_COERCE_INT_LOCAL] = &&op_coerce_int_local,
        [OP_COERCE_INT] = &&op_coerce_int,
        [OP_MAKE_CLOSURE] = &&op_make_closure,
        [OP_ADD] = &&op_bin,
        [OP_SUB] = &&op_bin,
        [OP_MUL] = &&op_bin,
        [OP_DIV] = &&op_bin,
        [OP_MOD] = &&op_bin,
        [OP_POW] = &&op_bin,
        [OP_NEG] = &&op_neg,
        [OP_POS] = &&op_pos,
        [OP_NOT] = &&op_not,
        [OP_BIT_NOT] = &&op_bit_not,
        [OP_BIT_AND] = &&op_bin,
        [OP_BIT_OR] = &&op_bin,
        [OP_BIT_XOR] = &&op_bin,
        [OP_SHL] = &&op_bin,
        [OP_SHR] = &&op_bin,
        [OP_EQ] = &&op_bin,
        [OP_NEQ] = &&op_bin,
        [OP_LT] = &&op_bin,
        [OP_LE] = &&op_bin,
        [OP_GT] = &&op_bin,
        [OP_GE] = &&op_bin,
        [OP_JMP] = &&op_jmp,
        [OP_JMP_IF_FALSE] = &&op_jmp_if_false,
        [OP_JMP_IF_TRUE] = &&op_jmp_if_true,
        [OP_JMP_IF_FALSE_PEEK] = &&op_jmp_if_false_peek,
        [OP_JMP_IF_TRUE_PEEK] = &&op_jmp_if_true_peek,
        [OP_REQUIRE_BOOL] = &&op_require_bool,
        [OP_COALESCE_SOME] = &&op_coalesce_some,
        [OP_FOR_PREP] = &&op_for_prep,
        [OP_FOR_STEP] = &&op_for_step,
        [OP_BUILD_LIST] = &&op_build_list,
        [OP_BUILD_TUPLE] = &&op_build_tuple,
        [OP_BUILD_RECORD] = &&op_build_record,
        [OP_BUILD_STRUCT] = &&op_build_struct,
        [OP_BUILD_VARIANT] = &&op_build_variant,
        [OP_BUILD_INTERP] = &&op_build_interp,
        [OP_GET_FIELD] = &&op_get_field,
        [OP_SET_FIELD] = &&op_set_field,
        [OP_GET_INDEX] = &&op_get_index,
        [OP_SET_INDEX] = &&op_set_index,
        [OP_MATCH_PAT] = &&op_match_pat,
        [OP_BIND_PAT] = &&op_bind_pat,
        [OP_CALL] = &&op_call,
        [OP_TAIL_CALL] = &&op_tail_call,
        [OP_CALL_SELF] = &&op_call_self,
        [OP_TAIL_CALL_SELF] = &&op_tail_call_self,
        [OP_CALL_BUILTIN] = &&op_call_builtin,
        [OP_AWAIT] = &&op_await,
        [OP_RETURN] = &&op_return,
    };

    RushVmCallFrame *fr;
    const RushChunk *chunk;
    RushInstr ins;

#define RELOAD_FRAME() \
    do { \
        fr = &vm->frames[vm->frame_count - 1]; \
        chunk = fr->chunk; \
    } while (0)

#define DISPATCH() \
    do { \
        if (RUSH_UNLIKELY(vm->steps_left == 0)) { \
            uint32_t sp_s = (fr->ip < chunk->code_len) ? chunk->spans[fr->ip] : 0; \
            uint32_t sp_e = (fr->ip < chunk->code_len) ? chunk->span_ends[fr->ip] : 0; \
            return rush_vm_err(vm, sp_s, sp_e, "Step budget exceeded"); \
        } \
        if (RUSH_UNLIKELY((vm->steps_left & 255u) == 0 && vm_should_cancel(vm))) { \
            uint32_t sp_s = (fr->ip < chunk->code_len) ? chunk->spans[fr->ip] : 0; \
            uint32_t sp_e = (fr->ip < chunk->code_len) ? chunk->span_ends[fr->ip] : 0; \
            return rush_vm_err(vm, sp_s, sp_e, "Execution cancelled"); \
        } \
        vm->steps_left--; \
        ins = chunk->code[fr->ip++]; \
        goto *dispatch[ins.op]; \
    } while (0)

#define SP_S (chunk->spans[fr->ip - 1])
#define SP_E (chunk->span_ends[fr->ip - 1])

    RELOAD_FRAME();
    DISPATCH();

op_const:
    vm_push(vm, chunk->constants[ins.b]);
    DISPATCH();

op_null:
    vm_push(vm, RUSH_VAL_NULL);
    DISPATCH();

op_true:
    vm_push(vm, RUSH_VAL_TRUE);
    DISPATCH();

op_false:
    vm_push(vm, RUSH_VAL_FALSE);
    DISPATCH();

op_pop:
    vm_pop(vm);
    DISPATCH();

op_dup:
    vm_push(vm, vm_peek(vm, 0));
    DISPATCH();

op_get_local: {
    RushVal v;
    if (fr->cells && ins.a < fr->cell_count && fr->cells[ins.a]) {
        v = fr->cells[ins.a]->value;
    } else {
        v = vm->stack[fr->stack_base + ins.a];
    }
    vm_push(vm, v);
    DISPATCH();
}

op_set_local: {
    RushVal v = vm_peek(vm, 0);
    if (fr->cells && ins.a < fr->cell_count && fr->cells[ins.a]) {
        fr->cells[ins.a]->value = v;
    } else {
        vm->stack[fr->stack_base + ins.a] = v;
    }
    DISPATCH();
}

op_init_cell: {
    if (fr->cells && chunk->captured_locals && ins.a < chunk->captured_cap &&
        chunk->captured_locals[ins.a]) {
        bool oom = false;
        RushObjUpval *uv = rush_make_upval(&vm->heap, RUSH_VAL_NULL, &oom);
        if (!vm_check_oom(vm, oom, SP_S, SP_E)) return false;
        fr->cells[ins.a] = uv;
    }
    DISPATCH();
}

op_get_upval:
    vm_push(vm, fr->closure->upvals[ins.a]->value);
    DISPATCH();

op_set_upval:
    fr->closure->upvals[ins.a]->value = vm_peek(vm, 0);
    DISPATCH();

op_add_local_imm: {
    RushVal *slotp = &vm->stack[fr->stack_base + ins.a];
    RushVal c = chunk->constants[ins.b];
    if (RUSH_LIKELY(rush_is_float(*slotp) && rush_is_float(c))) {
        *slotp = rush_val_float(rush_as_float(*slotp) + rush_as_float(c));
        vm_push(vm, *slotp);
        DISPATCH();
    }
    RushVal res;
    if (!eval_binop(vm, OP_ADD, *slotp, c, &res, SP_S, SP_E)) return false;
    *slotp = res;
    vm_push(vm, res);
    DISPATCH();
}

op_coerce_int_local: {
    RushVal *slotp = &vm->stack[fr->stack_base + ins.a];
    if (!rush_is_int(*slotp)) {
        int64_t iv;
        if (!rush_as_exact_i64(*slotp, &iv)) {
            return rush_vm_err(vm, SP_S, SP_E, "Binding value does not match its type annotation");
        }
        bool oom = false;
        *slotp = rush_val_int(&vm->heap, iv, &oom);
        if (!vm_check_oom(vm, oom, SP_S, SP_E)) return false;
    }
    DISPATCH();
}

op_coerce_int: {
    RushVal top = vm_peek(vm, 0);
    if (!rush_is_int(top)) {
        int64_t iv;
        if (!rush_as_exact_i64(top, &iv)) {
            return rush_vm_err(vm, SP_S, SP_E, "Binding value does not match its type annotation");
        }
        bool oom = false;
        vm->stack[vm->stack_len - 1] = rush_val_int(&vm->heap, iv, &oom);
        if (!vm_check_oom(vm, oom, SP_S, SP_E)) return false;
    }
    DISPATCH();
}

op_make_closure: {
    RushChunk *fn = vm->prog->chunks[ins.b];
    bool oom = false;
    RushVal cv = rush_make_closure(&vm->heap, fn, fn->upval_len, &oom);
    if (!vm_check_oom(vm, oom, SP_S, SP_E)) return false;
    RushObjClosure *cl = (RushObjClosure *)rush_as_obj(cv);
    for (size_t i = 0; i < fn->upval_len; i++) {
        RushUpvalDesc d = fn->upvalues[i];
        if (d.is_local) {
            if (!fr->cells || !fr->cells[d.index]) {
                RushObjUpval *uv = rush_make_upval(&vm->heap, vm->stack[fr->stack_base + d.index], &oom);
                if (!vm_check_oom(vm, oom, SP_S, SP_E)) return false;
                if (fr->cells && d.index < fr->cell_count) {
                    fr->cells[d.index] = uv;
                }
                cl->upvals[i] = uv;
            } else {
                cl->upvals[i] = fr->cells[d.index];
            }
        } else {
            cl->upvals[i] = fr->closure->upvals[d.index];
        }
    }
    vm_push(vm, cv);
    DISPATCH();
}

op_bin: {
    RushVal r = vm_pop(vm);
    RushVal l = vm_pop(vm);
    RushVal res;
    if (!eval_binop(vm, ins.op, l, r, &res, SP_S, SP_E)) return false;
    vm_push(vm, res);
    DISPATCH();
}

op_neg: {
    RushVal v = vm_pop(vm);
    if (rush_is_int(v)) {
        int64_t iv = rush_as_int(v), res;
        if (__builtin_sub_overflow(0, iv, &res)) return rush_vm_err(vm, SP_S, SP_E, "Integer overflow");
        bool oom = false;
        vm_push(vm, rush_val_int(&vm->heap, res, &oom));
        if (!vm_check_oom(vm, oom, SP_S, SP_E)) return false;
    } else if (rush_is_float(v)) {
        vm_push(vm, rush_val_float(-rush_as_float(v)));
    } else if (rush_is_obj_kind(v, OBJ_VEC)) {
        bool oom = false;
        RushVec rv = rush_simd_vec_neg(((RushObjVec *)rush_as_obj(v))->vec);
        vm_push(vm, rush_make_vec(&vm->heap, rv, &oom));
        if (!vm_check_oom(vm, oom, SP_S, SP_E)) return false;
    } else {
        return rush_vm_err(vm, SP_S, SP_E, "Invalid unary operand");
    }
    DISPATCH();
}

op_pos: {
    RushVal v = vm_peek(vm, 0);
    if (!rush_is_int(v) && !rush_is_float(v)) return rush_vm_err(vm, SP_S, SP_E, "Invalid unary operand");
    DISPATCH();
}

op_not: {
    RushVal v = vm_pop(vm);
    if (!rush_is_bool(v)) return rush_vm_err(vm, SP_S, SP_E, "Invalid unary operand");
    vm_push(vm, rush_val_bool(!rush_as_bool(v)));
    DISPATCH();
}

op_bit_not: {
    RushVal v = vm_pop(vm);
    int64_t iv;
    if (!rush_as_exact_i64(v, &iv)) return rush_vm_err(vm, SP_S, SP_E, "Bitwise operations require integer operands");
    bool oom = false;
    vm_push(vm, rush_val_int(&vm->heap, ~iv, &oom));
    if (!vm_check_oom(vm, oom, SP_S, SP_E)) return false;
    DISPATCH();
}

op_jmp:
    fr->ip = ins.b;
    DISPATCH();

op_jmp_if_false: {
    RushVal c = vm_pop(vm);
    if (!rush_is_bool(c)) return rush_vm_err(vm, SP_S, SP_E, "Condition must be boolean");
    if (!rush_as_bool(c)) fr->ip = ins.b;
    DISPATCH();
}

op_jmp_if_true: {
    RushVal c = vm_pop(vm);
    if (!rush_is_bool(c)) return rush_vm_err(vm, SP_S, SP_E, "Condition must be boolean");
    if (rush_as_bool(c)) fr->ip = ins.b;
    DISPATCH();
}

op_jmp_if_false_peek: {
    RushVal c = vm_peek(vm, 0);
    if (!rush_is_bool(c)) return rush_vm_err(vm, SP_S, SP_E, "Logical operand must be boolean");
    if (!rush_as_bool(c)) fr->ip = ins.b;
    DISPATCH();
}

op_jmp_if_true_peek: {
    RushVal c = vm_peek(vm, 0);
    if (!rush_is_bool(c)) return rush_vm_err(vm, SP_S, SP_E, "Logical operand must be boolean");
    if (rush_as_bool(c)) fr->ip = ins.b;
    DISPATCH();
}

op_require_bool: {
    RushVal c = vm_peek(vm, 0);
    if (!rush_is_bool(c)) {
        const char *msg = ins.imm8 == BOOL_REQ_GUARD   ? "Guard condition must be boolean"
                        : ins.imm8 == BOOL_REQ_OPERAND ? "Logical operand must be boolean"
                                                       : "Condition must be boolean";
        return rush_vm_err(vm, SP_S, SP_E, msg);
    }
    DISPATCH();
}

op_coalesce_some: {
    RushVal v = vm_pop(vm);
    if (!rush_is_obj_kind(v, OBJ_VARIANT)) return rush_vm_err(vm, SP_S, SP_E, "?? requires an Option on the left");
    RushObjVariant *vr = (RushObjVariant *)rush_as_obj(v);
    if (strcmp(vr->tag, "Some") == 0 && vr->len == 1) {
        vm_push(vm, vr->items[0]);
        fr->ip = ins.b;
    } else if (strcmp(vr->tag, "None") == 0 && vr->len == 0) {
        /* fall through to RHS fallback */
    } else {
        return rush_vm_err(vm, SP_S, SP_E, "?? requires an Option on the left");
    }
    DISPATCH();
}

op_for_prep: {
    RushVal it = vm_pop(vm);
    bool oom = false;
    RushIterFrame ifr = {0};
    if (rush_is_obj_kind(it, OBJ_SEQ) && ((RushObjSeq *)rush_as_obj(it))->seq_kind == SEQ_RANGE) {
        RushObjSeq *sq = (RushObjSeq *)rush_as_obj(it);
        bool fwd = false;
        if (!check_range_bounds(vm, sq->start, sq->end, sq->step, &fwd, SP_S, SP_E)) return false;
        ifr.is_fast_range = true;
        ifr.cur = sq->start;
        ifr.end = sq->end;
        ifr.step = sq->step;
        ifr.seq_or_list = it;
        ifr.index = 0;
    } else if (rush_is_obj_kind(it, OBJ_LIST) || rush_is_obj_kind(it, OBJ_TUPLE)) {
        ifr.is_fast_range = false;
        ifr.seq_or_list = it;
        ifr.index = 0;
    } else if (rush_is_obj_kind(it, OBJ_SEQ)) {
        /* Materialize general lazy sequence into list for `for` loop */
        RushVal nl = rush_make_list(&vm->heap, NULL, 0, &oom);
        if (!vm_check_oom(vm, oom, SP_S, SP_E)) return false;
        CollectEnv cenv = {.dst = (RushObjList *)rush_as_obj(nl)};
        bool stop = false;
        if (!iter_seq(vm, it, collect_emit, &cenv, &stop, SP_S, SP_E)) return false;
        ifr.is_fast_range = false;
        ifr.seq_or_list = nl;
        ifr.index = 0;
    } else {
        return rush_vm_err(vm, SP_S, SP_E, "Value is not iterable");
    }
    RushObjSeq copy = {.seq_kind = SEQ_LIST, .inner = ifr.seq_or_list, .count_param = 0};
    if (ifr.is_fast_range) {
        copy.seq_kind = SEQ_RANGE;
        copy.start = ifr.cur;
        copy.end = ifr.end;
        copy.step = ifr.step;
    }
    RushVal box = rush_make_seq(&vm->heap, copy, &oom);
    if (!vm_check_oom(vm, oom, SP_S, SP_E)) return false;
    vm->stack[fr->stack_base + ins.a] = box;
    DISPATCH();
}

op_for_step: {
    RushObjSeq *it = (RushObjSeq *)rush_as_obj(vm->stack[fr->stack_base + ins.a]);
    if (RUSH_LIKELY(it->seq_kind == SEQ_RANGE)) {
        double cur = it->start, end = it->end, step = it->step;
        bool fwd = step > 0.0;
        if (fwd ? (cur < end) : (cur > end)) {
            double nxt = cur + step;
            if (nxt == cur) return rush_vm_err(vm, SP_S, SP_E, "Range cannot advance finitely");
            it->start = nxt;
            vm_push(vm, rush_val_float(cur));
        } else {
            fr->ip = ins.b;
        }
        DISPATCH();
    }
    if (rush_is_obj_kind(it->inner, OBJ_LIST)) {
        RushObjList *l = (RushObjList *)rush_as_obj(it->inner);
        if (it->count_param < l->len) {
            vm_push(vm, l->items[it->count_param++]);
        } else {
            fr->ip = ins.b;
        }
    } else if (rush_is_obj_kind(it->inner, OBJ_TUPLE)) {
        RushObjTuple *t = (RushObjTuple *)rush_as_obj(it->inner);
        if (it->count_param < t->len) {
            vm_push(vm, t->items[it->count_param++]);
        } else {
            fr->ip = ins.b;
        }
    }
    DISPATCH();
}

op_build_list: {
    size_t cnt = ins.a;
    size_t start = vm->stack_len - cnt;
    bool oom = false;
    RushVal v = rush_make_list(&vm->heap, cnt ? &vm->stack[start] : NULL, cnt, &oom);
    if (!vm_check_oom(vm, oom, SP_S, SP_E)) return false;
    vm->stack_len = start;
    vm_push(vm, v);
    DISPATCH();
}

op_build_tuple: {
    size_t cnt = ins.a;
    size_t start = vm->stack_len - cnt;
    bool oom = false;
    RushVal v = rush_make_tuple(&vm->heap, cnt ? &vm->stack[start] : NULL, cnt, &oom);
    if (!vm_check_oom(vm, oom, SP_S, SP_E)) return false;
    vm->stack_len = start;
    vm_push(vm, v);
    DISPATCH();
}

op_build_record: {
    size_t cnt = ins.a;
    size_t start = vm->stack_len - 2 * cnt;
    bool oom = false;
    RushVal rv = rush_make_record(&vm->heap, cnt, &oom);
    if (!vm_check_oom(vm, oom, SP_S, SP_E)) return false;
    RushObjRecord *rec = (RushObjRecord *)rush_as_obj(rv);
    for (size_t i = 0; i < cnt; i++) {
        RushVal k = vm->stack[start + 2 * i];
        RushVal val = vm->stack[start + 2 * i + 1];
        if (rush_is_null(k)) {
            if (rush_is_obj_kind(val, OBJ_RECORD)) {
                RushObjRecord *src = (RushObjRecord *)rush_as_obj(val);
                for (size_t j = 0; j < src->len; j++) {
                    rush_record_set(&vm->heap, rec, src->entries[j].key, src->entries[j].val, &oom);
                    if (!vm_check_oom(vm, oom, SP_S, SP_E)) return false;
                }
            } else {
                return rush_vm_err(vm, SP_S, SP_E, "Spread requires a record");
            }
        } else {
            const char *ks = rush_intern(&vm->prog->interner, ((RushObjStr *)rush_as_obj(k))->data);
            rush_record_set(&vm->heap, rec, ks, val, &oom);
            if (!vm_check_oom(vm, oom, SP_S, SP_E)) return false;
        }
    }
    vm->stack_len = start;
    vm_push(vm, rv);
    DISPATCH();
}

op_build_struct: {
    const RushStructDesc *sd = &vm->prog->structs[ins.a];
    bool oom = false;
    if (ins.imm8 == 0) {
        size_t start = vm->stack_len - sd->field_count;
        RushVal st = rush_make_struct(&vm->heap, sd->name, sd->fields, &vm->stack[start], sd->field_count, &oom);
        if (!vm_check_oom(vm, oom, SP_S, SP_E)) return false;
        vm->stack_len = start;
        vm_push(vm, st);
    } else {
        RushVal rec_v = vm_pop(vm);
        if (!rush_is_obj_kind(rec_v, OBJ_RECORD)) return rush_vm_err(vm, SP_S, SP_E, "Struct constructor expects record");
        RushObjRecord *rec = (RushObjRecord *)rush_as_obj(rec_v);
        RushVal *vals = sd->field_count ? malloc(sd->field_count * sizeof(RushVal)) : NULL;
        for (size_t i = 0; i < sd->field_count; i++) {
            if (!rush_record_get(rec, sd->fields[i], &vals[i])) {
                free(vals);
                return rush_vm_err(vm, SP_S, SP_E, "Missing struct field");
            }
        }
        RushVal st = rush_make_struct(&vm->heap, sd->name, sd->fields, vals, sd->field_count, &oom);
        free(vals);
        if (!vm_check_oom(vm, oom, SP_S, SP_E)) return false;
        vm_push(vm, st);
    }
    DISPATCH();
}

op_build_variant: {
    size_t cnt = ins.a;
    const char *tag = ((RushObjStr *)rush_as_obj(chunk->constants[ins.b]))->data;
    size_t start = vm->stack_len - cnt;
    bool oom = false;
    RushVal vr = rush_make_variant(&vm->heap, tag, cnt ? &vm->stack[start] : NULL, cnt, &oom);
    if (!vm_check_oom(vm, oom, SP_S, SP_E)) return false;
    vm->stack_len = start;
    vm_push(vm, vr);
    DISPATCH();
}

op_build_interp: {
    size_t cnt = ins.a;
    size_t start = vm->stack_len - cnt;
    size_t cap = 64, len = 0;
    char *buf = malloc(cap);
    buf[0] = '\0';
    for (size_t i = 0; i < cnt; i++) {
        char *part = rush_format_val(vm->stack[start + i]);
        size_t plen = strlen(part);
        if (len + plen + 1 > cap) {
            cap = (len + plen + 1) * 2;
            buf = realloc(buf, cap);
        }
        memcpy(buf + len, part, plen);
        len += plen;
        buf[len] = '\0';
        free(part);
    }
    vm->stack_len = start;
    bool oom = false;
    RushVal sv = rush_make_str(&vm->heap, buf, len, &oom);
    free(buf);
    if (!vm_check_oom(vm, oom, SP_S, SP_E)) return false;
    vm_push(vm, sv);
    DISPATCH();
}

op_get_field: {
    const char *name = ((RushObjStr *)rush_as_obj(chunk->constants[ins.b]))->data;
    RushVal obj = vm_pop(vm);
    if (rush_is_obj_kind(obj, OBJ_VEC)) {
        RushVal res;
        if (!get_swizzle(vm, ((RushObjVec *)rush_as_obj(obj))->vec, name, &res, SP_S, SP_E)) return false;
        vm_push(vm, res);
    } else if (rush_is_obj_kind(obj, OBJ_RECORD)) {
        RushVal res;
        if (!rush_record_get((RushObjRecord *)rush_as_obj(obj), name, &res)) {
            return rush_vm_err(vm, SP_S, SP_E, "Missing record field");
        }
        vm_push(vm, res);
    } else if (rush_is_obj_kind(obj, OBJ_STRUCT)) {
        RushObjStruct *st = (RushObjStruct *)rush_as_obj(obj);
        bool found = false;
        for (size_t i = 0; i < st->len; i++) {
            if (strcmp(st->fields[i], name) == 0) {
                vm_push(vm, st->values[i]);
                found = true;
                break;
            }
        }
        if (!found) return rush_vm_err(vm, SP_S, SP_E, "Missing struct field");
    } else {
        return rush_vm_err(vm, SP_S, SP_E, "Field access unsupported");
    }
    DISPATCH();
}

op_set_field: {
    const char *name = ((RushObjStr *)rush_as_obj(chunk->constants[ins.b]))->data;
    RushVal val = vm_pop(vm);
    RushVal obj = vm_pop(vm);
    if (rush_is_obj_kind(obj, OBJ_VEC)) {
        if (!set_swizzle(vm, (RushObjVec *)rush_as_obj(obj), name, val, SP_S, SP_E)) return false;
        vm_push(vm, val);
    } else if (rush_is_obj_kind(obj, OBJ_RECORD)) {
        bool oom = false;
        const char *ks = rush_intern(&vm->prog->interner, name);
        rush_record_set(&vm->heap, (RushObjRecord *)rush_as_obj(obj), ks, val, &oom);
        if (!vm_check_oom(vm, oom, SP_S, SP_E)) return false;
        vm_push(vm, val);
    } else if (rush_is_obj_kind(obj, OBJ_STRUCT)) {
        RushObjStruct *st = (RushObjStruct *)rush_as_obj(obj);
        bool found = false;
        for (size_t i = 0; i < st->len; i++) {
            if (strcmp(st->fields[i], name) == 0) {
                st->values[i] = val;
                found = true;
                break;
            }
        }
        if (!found) return rush_vm_err(vm, SP_S, SP_E, "Missing struct field");
        vm_push(vm, val);
    } else {
        return rush_vm_err(vm, SP_S, SP_E, "Field assignment unsupported");
    }
    DISPATCH();
}

op_get_index: {
    RushVal idx_v = vm_pop(vm);
    RushVal obj = vm_pop(vm);
    if (rush_is_obj_kind(obj, OBJ_RECORD) && rush_is_obj_kind(idx_v, OBJ_STR)) {
        RushVal res;
        if (!rush_record_get((RushObjRecord *)rush_as_obj(obj), ((RushObjStr *)rush_as_obj(idx_v))->data, &res)) {
            return rush_vm_err(vm, SP_S, SP_E, "Missing record key");
        }
        vm_push(vm, res);
        DISPATCH();
    }
    int64_t idx;
    if (!rush_as_exact_i64(idx_v, &idx)) return rush_vm_err(vm, SP_S, SP_E, "Index must be integer");
    if (rush_is_obj_kind(obj, OBJ_LIST)) {
        RushObjList *l = (RushObjList *)rush_as_obj(obj);
        if (idx < 0 || (size_t)idx >= l->len) return rush_vm_err(vm, SP_S, SP_E, "Index out of bounds");
        vm_push(vm, l->items[idx]);
    } else if (rush_is_obj_kind(obj, OBJ_TUPLE)) {
        RushObjTuple *t = (RushObjTuple *)rush_as_obj(obj);
        if (idx < 0 || (size_t)idx >= t->len) return rush_vm_err(vm, SP_S, SP_E, "Index out of bounds");
        vm_push(vm, t->items[idx]);
    } else if (rush_is_obj_kind(obj, OBJ_VEC)) {
        RushVec v = ((RushObjVec *)rush_as_obj(obj))->vec;
        if (idx < 0 || (uint32_t)idx >= v.dim) return rush_vm_err(vm, SP_S, SP_E, "Vector index out of bounds");
        vm_push(vm, rush_val_float(v.v[idx]));
    } else {
        return rush_vm_err(vm, SP_S, SP_E, "Indexing unsupported");
    }
    DISPATCH();
}

op_set_index: {
    RushVal val = vm_pop(vm);
    RushVal idx_v = vm_pop(vm);
    RushVal obj = vm_pop(vm);
    if (!rush_is_obj_kind(obj, OBJ_LIST)) return rush_vm_err(vm, SP_S, SP_E, "Index assignment requires list");
    int64_t idx;
    if (!rush_as_exact_i64(idx_v, &idx)) return rush_vm_err(vm, SP_S, SP_E, "Index must be integer");
    RushObjList *l = (RushObjList *)rush_as_obj(obj);
    if (idx < 0 || (size_t)idx >= l->len) return rush_vm_err(vm, SP_S, SP_E, "Index out of bounds");
    if (ins.imm8 != ASSIGN_EQ) {
        RushOpcode bop = ins.imm8 == ASSIGN_ADD ? OP_ADD
                       : ins.imm8 == ASSIGN_SUB ? OP_SUB
                       : ins.imm8 == ASSIGN_MUL ? OP_MUL
                       : ins.imm8 == ASSIGN_DIV ? OP_DIV : OP_MOD;
        RushVal res;
        if (!eval_binop(vm, (uint8_t)bop, l->items[idx], val, &res, SP_S, SP_E)) return false;
        val = res;
    }
    l->items[idx] = val;
    vm_push(vm, val);
    DISPATCH();
}

op_match_pat: {
    bool ok = false;
    match_pat_rec(chunk->pats[ins.a], vm_peek(vm, 0), false, fr, &ok);
    if (!ok) fr->ip = ins.b;
    DISPATCH();
}

op_bind_pat: {
    RushVal v = vm_pop(vm);
    if (!bind_pat_with_vm(vm, fr, chunk->pats[ins.a], v, SP_S, SP_E)) return false;
    DISPATCH();
}

op_call: {
    size_t argc = ins.a;
    size_t callee_idx = vm->stack_len - argc - 1;
    RushVal callee = vm->stack[callee_idx];
    if (rush_is_builtin(callee)) {
        RushVal res;
        if (!eval_builtin(vm, rush_as_builtin(callee), &vm->stack[callee_idx + 1], argc, &res, SP_S, SP_E)) {
            return false;
        }
        vm->stack_len = callee_idx;
        vm_push(vm, res);
        DISPATCH();
    }
    if (!rush_is_obj_kind(callee, OBJ_CLOSURE)) {
        return rush_vm_err(vm, SP_S, SP_E, "Value is not callable");
    }
    RushObjClosure *cl = (RushObjClosure *)rush_as_obj(callee);
    const RushChunk *target = cl->fn;
    if (argc != target->arity) return rush_vm_err(vm, SP_S, SP_E, "Argument count mismatch");
    if (target->is_async) {
        RushVal th = RUSH_VAL_NULL;
        if (!vm_spawn_async_task(vm, callee, argc ? &vm->stack[callee_idx + 1] : NULL, argc, &th, SP_S, SP_E)) {
            return false;
        }
        vm->stack_len = callee_idx;
        vm_push(vm, th);
        DISPATCH();
    }
    if (vm->frame_count >= vm->limits.max_depth) return rush_vm_err(vm, SP_S, SP_E, "Call stack overflow");

    RushObjUpval **cells = NULL;
    if (!alloc_frame_cells(vm, target, &cells, SP_S, SP_E)) return false;
    size_t new_base = callee_idx + 1;
    size_t needed = new_base + target->local_count;
    while (vm->stack_cap < needed) {
        vm->stack_cap *= 2;
        vm->stack = realloc(vm->stack, vm->stack_cap * sizeof(RushVal));
    }
    for (size_t k = vm->stack_len; k < needed; k++) {
        vm->stack[k] = RUSH_VAL_NULL;
    }
    vm->stack_len = needed;
    if (vm->frame_count == vm->frame_cap) {
        vm->frame_cap *= 2;
        vm->frames = realloc(vm->frames, vm->frame_cap * sizeof(RushVmCallFrame));
    }
    vm->frames[vm->frame_count++] = (RushVmCallFrame){
        .closure = cl,
        .chunk = target,
        .ip = 0,
        .stack_base = new_base,
        .cells = cells,
        .cell_count = target->local_count,
    };
    RELOAD_FRAME();
    DISPATCH();
}

op_tail_call: {
    size_t argc = ins.a;
    size_t callee_idx = vm->stack_len - argc - 1;
    RushVal callee = vm->stack[callee_idx];
    if (rush_is_builtin(callee)) {
        RushVal res;
        if (!eval_builtin(vm, rush_as_builtin(callee), &vm->stack[callee_idx + 1], argc, &res, SP_S, SP_E)) {
            return false;
        }
        vm->stack_len = callee_idx;
        vm_push(vm, res);
        DISPATCH();
    }
    if (!rush_is_obj_kind(callee, OBJ_CLOSURE)) {
        return rush_vm_err(vm, SP_S, SP_E, "Value is not callable");
    }
    RushObjClosure *cl = (RushObjClosure *)rush_as_obj(callee);
    const RushChunk *target = cl->fn;
    if (argc != target->arity) return rush_vm_err(vm, SP_S, SP_E, "Argument count mismatch");
    if (target->is_async) {
        RushVal th = RUSH_VAL_NULL;
        if (!vm_spawn_async_task(vm, callee, argc ? &vm->stack[callee_idx + 1] : NULL, argc, &th, SP_S, SP_E)) {
            return false;
        }
        vm->stack_len = callee_idx;
        vm_push(vm, th);
        DISPATCH();
    }
    RushObjUpval **cells = NULL;
    if (!alloc_frame_cells(vm, target, &cells, SP_S, SP_E)) return false;

    memmove(&vm->stack[fr->stack_base], &vm->stack[callee_idx + 1], argc * sizeof(RushVal));
    size_t needed = fr->stack_base + target->local_count;
    while (vm->stack_cap < needed) {
        vm->stack_cap *= 2;
        vm->stack = realloc(vm->stack, vm->stack_cap * sizeof(RushVal));
    }
    for (size_t k = fr->stack_base + argc; k < needed; k++) {
        vm->stack[k] = RUSH_VAL_NULL;
    }
    vm->stack_len = needed;
    fr->closure = cl;
    fr->chunk = target;
    fr->ip = 0;
    fr->cells = cells;
    fr->cell_count = target->local_count;
    RELOAD_FRAME();
    DISPATCH();
}

op_call_self: {
    size_t argc = ins.a;
    if (argc != chunk->arity) return rush_vm_err(vm, SP_S, SP_E, "Argument count mismatch");
    if (chunk->is_async) {
        RushVal th = RUSH_VAL_NULL;
        size_t arg_start = vm->stack_len - argc;
        if (!vm_spawn_async_task(vm, rush_val_obj(&fr->closure->hdr),
                                 argc ? &vm->stack[arg_start] : NULL, argc, &th, SP_S, SP_E)) {
            return false;
        }
        vm->stack_len = arg_start;
        vm_push(vm, th);
        DISPATCH();
    }
    if (vm->frame_count >= vm->limits.max_depth) return rush_vm_err(vm, SP_S, SP_E, "Call stack overflow");
    RushObjUpval **cells = NULL;
    if (!alloc_frame_cells(vm, chunk, &cells, SP_S, SP_E)) return false;
    size_t new_base = vm->stack_len - argc;
    size_t needed = new_base + chunk->local_count;
    while (vm->stack_cap < needed) {
        vm->stack_cap *= 2;
        vm->stack = realloc(vm->stack, vm->stack_cap * sizeof(RushVal));
    }
    for (size_t k = vm->stack_len; k < needed; k++) {
        vm->stack[k] = RUSH_VAL_NULL;
    }
    vm->stack_len = needed;
    if (vm->frame_count == vm->frame_cap) {
        vm->frame_cap *= 2;
        vm->frames = realloc(vm->frames, vm->frame_cap * sizeof(RushVmCallFrame));
    }
    RushObjClosure *cl = fr->closure;
    const RushChunk *target = chunk;
    vm->frames[vm->frame_count++] = (RushVmCallFrame){
        .closure = cl,
        .chunk = target,
        .ip = 0,
        .stack_base = new_base,
        .cells = cells,
        .cell_count = target->local_count,
    };
    RELOAD_FRAME();
    DISPATCH();
}

op_tail_call_self: {
    size_t argc = ins.a;
    if (argc != chunk->arity) return rush_vm_err(vm, SP_S, SP_E, "Argument count mismatch");
    if (chunk->is_async) {
        RushVal th = RUSH_VAL_NULL;
        size_t arg_start = vm->stack_len - argc;
        if (!vm_spawn_async_task(vm, rush_val_obj(&fr->closure->hdr),
                                 argc ? &vm->stack[arg_start] : NULL, argc, &th, SP_S, SP_E)) {
            return false;
        }
        vm->stack_len = arg_start;
        vm_push(vm, th);
        DISPATCH();
    }
    RushObjUpval **cells = NULL;
    if (!alloc_frame_cells(vm, chunk, &cells, SP_S, SP_E)) return false;
    size_t arg_start = vm->stack_len - argc;
    memmove(&vm->stack[fr->stack_base], &vm->stack[arg_start], argc * sizeof(RushVal));
    vm->stack_len = fr->stack_base + chunk->local_count;
    for (size_t k = fr->stack_base + argc; k < vm->stack_len; k++) {
        vm->stack[k] = RUSH_VAL_NULL;
    }
    fr->ip = 0;
    fr->cells = cells;
    DISPATCH();
}

op_call_builtin: {
    size_t argc = ins.a;
    size_t arg_start = vm->stack_len - argc;
    RushVal res;
    if (!eval_builtin(vm, (RushBuiltinId)ins.b, argc ? &vm->stack[arg_start] : NULL, argc, &res, SP_S, SP_E)) {
        return false;
    }
    vm->stack_len = arg_start;
    vm_push(vm, res);
    DISPATCH();
}

op_await: {
    RushVal v = vm_pop(vm);
    RushVal res = RUSH_VAL_NULL;
    if (!vm_await_task(vm, v, &res, SP_S, SP_E)) return false;
    vm_push(vm, res);
    DISPATCH();
}

op_return: {
    RushVal ret = vm_pop(vm);
    size_t old_base = fr->stack_base;
    /* If caller invoked via OP_CALL, slot old_base - 1 holds callee closure; if OP_CALL_SELF, it didn't push callee! */
    bool has_callee_slot = false;
    if (vm->frame_count > stop_frame_depth + 1) {
        const RushVmCallFrame *caller = &vm->frames[vm->frame_count - 2];
        uint8_t call_op = caller->chunk->code[caller->ip - 1].op;
        has_callee_slot = (call_op == OP_CALL || call_op == OP_TAIL_CALL);
    }
    vm->frame_count--;
    vm->stack_len = has_callee_slot ? (old_base - 1) : old_base;
    vm_push(vm, ret);
    if (vm->frame_count <= stop_frame_depth) {
        return true;
    }
    RELOAD_FRAME();
    DISPATCH();
}
}

bool rush_vm_invoke_callable(RushVm *vm, RushVal callee, const RushVal *args, size_t argc, RushVal *out, uint32_t s, uint32_t e) {
    if (rush_is_builtin(callee)) {
        return eval_builtin(vm, rush_as_builtin(callee), args, argc, out, s, e);
    }
    if (!rush_is_obj_kind(callee, OBJ_CLOSURE)) {
        return rush_vm_err(vm, s, e, "Value is not callable");
    }
    RushObjClosure *cl = (RushObjClosure *)rush_as_obj(callee);
    const RushChunk *target = cl->fn;
    if (argc != target->arity) return rush_vm_err(vm, s, e, "Argument count mismatch");
    if (target->is_async) {
        return vm_spawn_async_task(vm, callee, args, argc, out, s, e);
    }
    if (vm->frame_count >= vm->limits.max_depth) return rush_vm_err(vm, s, e, "Call stack overflow");

    RushObjUpval **cells = NULL;
    if (!alloc_frame_cells(vm, target, &cells, s, e)) return false;

    size_t stop_depth = vm->frame_count;
    size_t new_base = vm->stack_len;
    size_t needed = new_base + target->local_count;
    while (vm->stack_cap < needed) {
        vm->stack_cap *= 2;
        vm->stack = realloc(vm->stack, vm->stack_cap * sizeof(RushVal));
    }
    for (size_t i = 0; i < argc; i++) {
        vm->stack[new_base + i] = args[i];
    }
    for (size_t k = new_base + argc; k < needed; k++) {
        vm->stack[k] = RUSH_VAL_NULL;
    }
    vm->stack_len = needed;

    if (vm->frame_count == vm->frame_cap) {
        vm->frame_cap *= 2;
        vm->frames = realloc(vm->frames, vm->frame_cap * sizeof(RushVmCallFrame));
    }
    vm->frames[vm->frame_count++] = (RushVmCallFrame){
        .closure = cl,
        .chunk = target,
        .ip = 0,
        .stack_base = new_base,
        .cells = cells,
        .cell_count = target->local_count,
    };
    if (!vm_run_loop(vm, stop_depth)) return false;
    *out = vm_pop(vm);
    return true;
}

RushResult rush_vm_execute(RushBytecodeProgram *prog, RushLimits limits) {
    RushTaskGroup root_group;
    rush_group_init(&root_group, limits.cancel_flag);

    RushVm vm = {0};
    vm.prog = prog;
    rush_heap_init(&vm.heap, limits.max_heap_bytes ? limits.max_heap_bytes : 64u * 1024u * 1024u, false);
    vm.limits = limits;
    vm.steps_left = limits.max_steps ? limits.max_steps : 1000000ULL;
    if (vm.limits.max_depth == 0) vm.limits.max_depth = 512;
    vm.group = &root_group;

    vm.stack_cap = 1024;
    vm.stack = malloc(vm.stack_cap * sizeof(RushVal));
    vm.frame_cap = 256;
    vm.frames = malloc(vm.frame_cap * sizeof(RushVmCallFrame));

    bool oom = false;
    RushVal main_cl_v = rush_make_closure(&vm.heap, prog->main_chunk, 0, &oom);
    RushObjClosure *main_cl = (RushObjClosure *)rush_as_obj(main_cl_v);
    RushObjUpval **cells = NULL;
    alloc_frame_cells(&vm, prog->main_chunk, &cells, 0, 0);

    size_t needed = prog->main_chunk->local_count;
    for (size_t i = 0; i < needed; i++) {
        vm.stack[i] = RUSH_VAL_NULL;
    }
    vm.stack_len = needed;
    vm.frames[vm.frame_count++] = (RushVmCallFrame){
        .closure = main_cl,
        .chunk = prog->main_chunk,
        .ip = 0,
        .stack_base = 0,
        .cells = cells,
        .cell_count = prog->main_chunk->local_count,
    };

    RushResult res = {.ok = false};
    if (!vm.has_error && vm_run_loop(&vm, 0)) {
        RushVal val = vm_pop(&vm);
        res = rush_val_to_result(val);
    } else {
        res.ok = false;
        res.span_start = vm.err_start;
        res.span_end = vm.err_end;
        res.error = strdup(vm.has_error ? vm.error_msg : "VM execution error");
    }

    rush_group_cancel(&root_group);
    rush_group_drain(&root_group);
    rush_heap_destroy(&vm.heap);
    free(vm.stack);
    free(vm.frames);
    return res;
}
