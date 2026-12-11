#include "value.h"
#include "runtime.h"

#include <stdio.h>
#include <stdlib.h>

void rush_heap_init(RushHeap *h, size_t max_bytes, bool is_const) {
    h->head = NULL;
    h->bytes_used = 0;
    h->max_bytes = max_bytes;
    h->is_const = is_const;
}

void rush_heap_destroy(RushHeap *h) {
    RushObj *cur = h->head;
    while (cur) {
        RushObj *next = cur->next;
        if (cur->kind == OBJ_LIST) {
            free(((RushObjList *)cur)->items);
        } else if (cur->kind == OBJ_RECORD) {
            free(((RushObjRecord *)cur)->entries);
        } else if (cur->kind == OBJ_STRUCT) {
            RushObjStruct *st = (RushObjStruct *)cur;
            free((void *)st->fields);
            free(st->values);
        } else if (cur->kind == OBJ_CLOSURE) {
            free(((RushObjClosure *)cur)->upvals);
        } else if (cur->kind == OBJ_TASK) {
            rush_vm_task_release(((RushObjTask *)cur)->task);
        } else if (cur->kind == OBJ_CHANNEL) {
            rush_chan_release(((RushObjChannel *)cur)->ch);
        }
        free(cur);
        cur = next;
    }
    h->head = NULL;
    h->bytes_used = 0;
}

void *rush_heap_alloc_raw(RushHeap *h, size_t bytes, bool *out_oom) {
    if (h->bytes_used + bytes > h->max_bytes) {
        if (out_oom) {
            *out_oom = true;
        }
        return NULL;
    }
    void *ptr = aligned_alloc(64, ((bytes + 63u) / 64u) * 64u);
    if (!ptr) {
        if (out_oom) {
            *out_oom = true;
        }
        return NULL;
    }
    memset(ptr, 0, bytes);
    h->bytes_used += bytes;
    return ptr;
}

static RushObj *alloc_obj(RushHeap *h, RushObjKind kind, size_t total_bytes, bool *out_oom) {
    RushObj *obj = rush_heap_alloc_raw(h, total_bytes, out_oom);
    if (!obj) {
        return NULL;
    }
    obj->kind = (uint32_t)kind;
    obj->flags = h->is_const ? 1u : 0u;
    obj->alloc_bytes = total_bytes;
    obj->next = h->head;
    h->head = obj;
    return obj;
}

RushVal rush_val_int(RushHeap *h, int64_t i, bool *out_oom) {
    if (i >= RUSH_INT48_MIN && i <= RUSH_INT48_MAX) {
        return RUSH_TAG_INT48 | ((uint64_t)i & RUSH_PAYLOAD_MASK);
    }
    RushObjInt64 *o = (RushObjInt64 *)alloc_obj(h, OBJ_INT64, sizeof(RushObjInt64), out_oom);
    if (!o) {
        return RUSH_VAL_NULL;
    }
    o->value = i;
    return rush_val_obj(&o->hdr);
}

RushVal rush_make_vec(RushHeap *h, RushVec vec, bool *out_oom) {
    RushObjVec *o = (RushObjVec *)alloc_obj(h, OBJ_VEC, sizeof(RushObjVec), out_oom);
    if (!o) {
        return RUSH_VAL_NULL;
    }
    o->vec = vec;
    return rush_val_obj(&o->hdr);
}

RushVal rush_make_mat4(RushHeap *h, RushMat4 mat, bool *out_oom) {
    RushObjMat4 *o = (RushObjMat4 *)alloc_obj(h, OBJ_MAT4, sizeof(RushObjMat4), out_oom);
    if (!o) {
        return RUSH_VAL_NULL;
    }
    o->mat = mat;
    return rush_val_obj(&o->hdr);
}

RushVal rush_make_str(RushHeap *h, const char *s, size_t len, bool *out_oom) {
    RushObjStr *o = (RushObjStr *)alloc_obj(h, OBJ_STR, sizeof(RushObjStr) + len + 1, out_oom);
    if (!o) {
        return RUSH_VAL_NULL;
    }
    o->len = (uint32_t)len;
    o->hash = rush_hw_hash_bytes(s, len);
    if (len > 0) {
        memcpy(o->data, s, len);
    }
    o->data[len] = '\0';
    return rush_val_obj(&o->hdr);
}

RushVal rush_make_list(RushHeap *h, const RushVal *items, size_t len, bool *out_oom) {
    RushObjList *o = (RushObjList *)alloc_obj(h, OBJ_LIST, sizeof(RushObjList), out_oom);
    if (!o) {
        return RUSH_VAL_NULL;
    }
    size_t cap = len > 4 ? len : 4;
    if (h->bytes_used + cap * sizeof(RushVal) > h->max_bytes) {
        if (out_oom) {
            *out_oom = true;
        }
        return RUSH_VAL_NULL;
    }
    o->items = malloc(cap * sizeof(RushVal));
    if (!o->items) {
        if (out_oom) {
            *out_oom = true;
        }
        return RUSH_VAL_NULL;
    }
    h->bytes_used += cap * sizeof(RushVal);
    o->len = len;
    o->cap = cap;
    if (len > 0 && items) {
        memcpy(o->items, items, len * sizeof(RushVal));
    }
    return rush_val_obj(&o->hdr);
}

void rush_list_push(RushHeap *h, RushObjList *list, RushVal v, bool *out_oom) {
    if (list->len == list->cap) {
        size_t new_cap = list->cap ? list->cap * 2 : 8;
        size_t delta = (new_cap - list->cap) * sizeof(RushVal);
        if (h->bytes_used + delta > h->max_bytes) {
            if (out_oom) {
                *out_oom = true;
            }
            return;
        }
        RushVal *next = realloc(list->items, new_cap * sizeof(RushVal));
        if (!next) {
            if (out_oom) {
                *out_oom = true;
            }
            return;
        }
        list->items = next;
        list->cap = new_cap;
        h->bytes_used += delta;
    }
    list->items[list->len++] = v;
}

RushVal rush_make_tuple(RushHeap *h, const RushVal *items, size_t len, bool *out_oom) {
    RushObjTuple *o = (RushObjTuple *)alloc_obj(
        h,
        OBJ_TUPLE,
        sizeof(RushObjTuple) + len * sizeof(RushVal),
        out_oom
    );
    if (!o) {
        return RUSH_VAL_NULL;
    }
    o->len = len;
    if (len > 0 && items) {
        memcpy(o->items, items, len * sizeof(RushVal));
    }
    return rush_val_obj(&o->hdr);
}

RushVal rush_make_record(RushHeap *h, size_t cap, bool *out_oom) {
    RushObjRecord *o = (RushObjRecord *)alloc_obj(h, OBJ_RECORD, sizeof(RushObjRecord), out_oom);
    if (!o) {
        return RUSH_VAL_NULL;
    }
    cap = cap > 4 ? cap : 4;
    if (h->bytes_used + cap * sizeof(RushRecordEntry) > h->max_bytes) {
        if (out_oom) {
            *out_oom = true;
        }
        return RUSH_VAL_NULL;
    }
    o->entries = calloc(cap, sizeof(RushRecordEntry));
    if (!o->entries) {
        if (out_oom) {
            *out_oom = true;
        }
        return RUSH_VAL_NULL;
    }
    h->bytes_used += cap * sizeof(RushRecordEntry);
    o->len = 0;
    o->cap = cap;
    return rush_val_obj(&o->hdr);
}

bool rush_record_get(const RushObjRecord *rec, const char *key, RushVal *out) {
    for (size_t i = 0; i < rec->len; i++) {
        if (rec->entries[i].key == key || strcmp(rec->entries[i].key, key) == 0) {
            if (out) {
                *out = rec->entries[i].val;
            }
            return true;
        }
    }
    return false;
}

void rush_record_set(RushHeap *h, RushObjRecord *rec, const char *key, RushVal val, bool *out_oom) {
    for (size_t i = 0; i < rec->len; i++) {
        if (rec->entries[i].key == key || strcmp(rec->entries[i].key, key) == 0) {
            rec->entries[i].val = val;
            return;
        }
    }
    if (rec->len == rec->cap) {
        size_t new_cap = rec->cap ? rec->cap * 2 : 8;
        size_t delta = (new_cap - rec->cap) * sizeof(RushRecordEntry);
        if (h->bytes_used + delta > h->max_bytes) {
            if (out_oom) {
                *out_oom = true;
            }
            return;
        }
        RushRecordEntry *next = realloc(rec->entries, new_cap * sizeof(RushRecordEntry));
        if (!next) {
            if (out_oom) {
                *out_oom = true;
            }
            return;
        }
        rec->entries = next;
        rec->cap = new_cap;
        h->bytes_used += delta;
    }
    rec->entries[rec->len++] = (RushRecordEntry){.key = key, .val = val};
}

RushVal rush_make_struct(
    RushHeap *h,
    const char *type_name,
    const char **fields,
    const RushVal *values,
    size_t len,
    bool *out_oom
) {
    RushObjStruct *o = (RushObjStruct *)alloc_obj(h, OBJ_STRUCT, sizeof(RushObjStruct), out_oom);
    if (!o) {
        return RUSH_VAL_NULL;
    }
    o->type_name = type_name;
    o->len = len;
    if (len > 0) {
        size_t extra = len * (sizeof(const char *) + sizeof(RushVal));
        if (h->bytes_used + extra > h->max_bytes) {
            if (out_oom) {
                *out_oom = true;
            }
            return RUSH_VAL_NULL;
        }
        o->fields = malloc(len * sizeof(const char *));
        o->values = malloc(len * sizeof(RushVal));
        if (!o->fields || !o->values) {
            free((void *)o->fields);
            free(o->values);
            o->fields = NULL;
            o->values = NULL;
            if (out_oom) {
                *out_oom = true;
            }
            return RUSH_VAL_NULL;
        }
        h->bytes_used += extra;
        memcpy((void *)o->fields, fields, len * sizeof(const char *));
        memcpy(o->values, values, len * sizeof(RushVal));
    }
    return rush_val_obj(&o->hdr);
}

RushVal rush_make_variant(
    RushHeap *h,
    const char *tag,
    const RushVal *items,
    size_t len,
    bool *out_oom
) {
    RushObjVariant *o = (RushObjVariant *)alloc_obj(
        h,
        OBJ_VARIANT,
        sizeof(RushObjVariant) + len * sizeof(RushVal),
        out_oom
    );
    if (!o) {
        return RUSH_VAL_NULL;
    }
    o->tag = tag;
    o->len = len;
    if (len > 0 && items) {
        memcpy(o->items, items, len * sizeof(RushVal));
    }
    return rush_val_obj(&o->hdr);
}

RushVal rush_make_closure(RushHeap *h, RushChunk *fn, size_t upval_count, bool *out_oom) {
    RushObjClosure *o = (RushObjClosure *)alloc_obj(h, OBJ_CLOSURE, sizeof(RushObjClosure), out_oom);
    if (!o) {
        return RUSH_VAL_NULL;
    }
    o->fn = fn;
    o->upval_count = upval_count;
    if (upval_count > 0) {
        o->upvals = calloc(upval_count, sizeof(RushObjUpval *));
        h->bytes_used += upval_count * sizeof(RushObjUpval *);
    }
    return rush_val_obj(&o->hdr);
}

RushObjUpval *rush_make_upval(RushHeap *h, RushVal init, bool *out_oom) {
    RushObjUpval *o = (RushObjUpval *)alloc_obj(h, OBJ_UPVALUE, sizeof(RushObjUpval), out_oom);
    if (!o) {
        return NULL;
    }
    o->value = init;
    return o;
}

RushVal rush_make_seq(RushHeap *h, RushObjSeq proto, bool *out_oom) {
    RushObjSeq *o = (RushObjSeq *)alloc_obj(h, OBJ_SEQ, sizeof(RushObjSeq), out_oom);
    if (!o) {
        return RUSH_VAL_NULL;
    }
    RushObj hdr = o->hdr;
    *o = proto;
    o->hdr = hdr;
    return rush_val_obj(&o->hdr);
}

RushVal rush_make_arena(
    RushHeap *h,
    const char *name,
    size_t max_cells,
    bool persistent,
    bool allow_escape,
    bool *out_oom
) {
    RushObjArena *o = (RushObjArena *)alloc_obj(h, OBJ_ARENA, sizeof(RushObjArena), out_oom);
    if (!o) {
        return RUSH_VAL_NULL;
    }
    o->name = name;
    o->max_cells = max_cells;
    o->persistent = persistent;
    o->allow_escape = allow_escape;
    return rush_val_obj(&o->hdr);
}

RushVal rush_make_task(RushHeap *h, struct RushVmTask *task, bool *out_oom) {
    RushObjTask *o = (RushObjTask *)alloc_obj(h, OBJ_TASK, sizeof(RushObjTask), out_oom);
    if (!o) {
        return RUSH_VAL_NULL;
    }
    rush_vm_task_retain(task);
    o->task = task;
    return rush_val_obj(&o->hdr);
}

RushVal rush_make_channel(RushHeap *h, struct RushChannel *ch, bool *out_oom) {
    RushObjChannel *o = (RushObjChannel *)alloc_obj(h, OBJ_CHANNEL, sizeof(RushObjChannel), out_oom);
    if (!o) {
        return RUSH_VAL_NULL;
    }
    rush_chan_retain(ch);
    o->ch = ch;
    return rush_val_obj(&o->hdr);
}

typedef struct CloneEntry {
    const RushObj *src;
    RushVal dst;
} CloneEntry;

typedef struct CloneMemo {
    CloneEntry inline_buf[16];
    CloneEntry *entries;
    size_t len;
    size_t cap;
} CloneMemo;

static bool clone_memo_find(const CloneMemo *m, const RushObj *src, RushVal *out) {
    for (size_t i = 0; i < m->len; i++) {
        if (m->entries[i].src == src) {
            *out = m->entries[i].dst;
            return true;
        }
    }
    return false;
}

static void clone_memo_put(CloneMemo *m, const RushObj *src, RushVal dst) {
    if (m->len == m->cap) {
        size_t ncap = m->cap ? m->cap * 2u : 32u;
        CloneEntry *nb = malloc(ncap * sizeof(CloneEntry));
        memcpy(nb, m->entries, m->len * sizeof(CloneEntry));
        if (m->entries != m->inline_buf) free(m->entries);
        m->entries = nb;
        m->cap = ncap;
    }
    m->entries[m->len++] = (CloneEntry){.src = src, .dst = dst};
}

static RushVal deep_clone_rec(RushHeap *dst, RushVal v, CloneMemo *memo, bool *out_oom) {
    if (!rush_is_obj(v)) {
        return v;
    }
    const RushObj *o = rush_as_obj(v);
    RushVal cached = RUSH_VAL_NULL;
    if (clone_memo_find(memo, o, &cached)) {
        return cached;
    }
    switch ((RushObjKind)o->kind) {
        case OBJ_INT64:
            return rush_val_int(dst, ((const RushObjInt64 *)o)->value, out_oom);
        case OBJ_VEC:
            return rush_make_vec(dst, ((const RushObjVec *)o)->vec, out_oom);
        case OBJ_MAT4:
            return rush_make_mat4(dst, ((const RushObjMat4 *)o)->mat, out_oom);
        case OBJ_STR: {
            const RushObjStr *s = (const RushObjStr *)o;
            return rush_make_str(dst, s->data, s->len, out_oom);
        }
        case OBJ_LIST: {
            const RushObjList *src = (const RushObjList *)o;
            RushVal nv = rush_make_list(dst, NULL, src->len, out_oom);
            if (out_oom && *out_oom) return RUSH_VAL_NULL;
            clone_memo_put(memo, o, nv);
            RushObjList *nl = (RushObjList *)rush_as_obj(nv);
            for (size_t i = 0; i < src->len; i++) {
                nl->items[i] = deep_clone_rec(dst, src->items[i], memo, out_oom);
                if (out_oom && *out_oom) return RUSH_VAL_NULL;
            }
            return nv;
        }
        case OBJ_TUPLE: {
            const RushObjTuple *src = (const RushObjTuple *)o;
            RushVal nv = rush_make_tuple(dst, NULL, src->len, out_oom);
            if (out_oom && *out_oom) return RUSH_VAL_NULL;
            clone_memo_put(memo, o, nv);
            RushObjTuple *nt = (RushObjTuple *)rush_as_obj(nv);
            for (size_t i = 0; i < src->len; i++) {
                nt->items[i] = deep_clone_rec(dst, src->items[i], memo, out_oom);
                if (out_oom && *out_oom) return RUSH_VAL_NULL;
            }
            return nv;
        }
        case OBJ_RECORD: {
            const RushObjRecord *src = (const RushObjRecord *)o;
            RushVal nv = rush_make_record(dst, src->len, out_oom);
            if (out_oom && *out_oom) return RUSH_VAL_NULL;
            clone_memo_put(memo, o, nv);
            RushObjRecord *nr = (RushObjRecord *)rush_as_obj(nv);
            for (size_t i = 0; i < src->len; i++) {
                RushVal cv = deep_clone_rec(dst, src->entries[i].val, memo, out_oom);
                if (out_oom && *out_oom) return RUSH_VAL_NULL;
                rush_record_set(dst, nr, src->entries[i].key, cv, out_oom);
                if (out_oom && *out_oom) return RUSH_VAL_NULL;
            }
            return nv;
        }
        case OBJ_STRUCT: {
            const RushObjStruct *src = (const RushObjStruct *)o;
            RushVal *vals = src->len ? malloc(src->len * sizeof(RushVal)) : NULL;
            for (size_t i = 0; i < src->len; i++) {
                vals[i] = deep_clone_rec(dst, src->values[i], memo, out_oom);
                if (out_oom && *out_oom) { free(vals); return RUSH_VAL_NULL; }
            }
            RushVal nv = rush_make_struct(dst, src->type_name, src->fields, vals, src->len, out_oom);
            free(vals);
            if (!(out_oom && *out_oom)) clone_memo_put(memo, o, nv);
            return nv;
        }
        case OBJ_VARIANT: {
            const RushObjVariant *src = (const RushObjVariant *)o;
            RushVal nv = rush_make_variant(dst, src->tag, NULL, src->len, out_oom);
            if (out_oom && *out_oom) return RUSH_VAL_NULL;
            clone_memo_put(memo, o, nv);
            RushObjVariant *nvar = (RushObjVariant *)rush_as_obj(nv);
            for (size_t i = 0; i < src->len; i++) {
                nvar->items[i] = deep_clone_rec(dst, src->items[i], memo, out_oom);
                if (out_oom && *out_oom) return RUSH_VAL_NULL;
            }
            return nv;
        }
        case OBJ_CLOSURE: {
            const RushObjClosure *src = (const RushObjClosure *)o;
            RushVal nv = rush_make_closure(dst, src->fn, src->upval_count, out_oom);
            if (out_oom && *out_oom) return RUSH_VAL_NULL;
            /* Insert closure into memo BEFORE cloning upvalues so self/mutual recursion terminates! */
            clone_memo_put(memo, o, nv);
            RushObjClosure *nc = (RushObjClosure *)rush_as_obj(nv);
            for (size_t i = 0; i < src->upval_count; i++) {
                RushVal iv = src->upvals[i] ? deep_clone_rec(dst, src->upvals[i]->value, memo, out_oom)
                                            : RUSH_VAL_NULL;
                if (out_oom && *out_oom) return RUSH_VAL_NULL;
                nc->upvals[i] = rush_make_upval(dst, iv, out_oom);
                if (out_oom && *out_oom) return RUSH_VAL_NULL;
            }
            return nv;
        }
        case OBJ_UPVALUE:
            return deep_clone_rec(dst, ((const RushObjUpval *)o)->value, memo, out_oom);
        case OBJ_SEQ: {
            RushObjSeq proto = *(const RushObjSeq *)o;
            proto.inner = deep_clone_rec(dst, proto.inner, memo, out_oom);
            if (out_oom && *out_oom) return RUSH_VAL_NULL;
            proto.other = deep_clone_rec(dst, proto.other, memo, out_oom);
            if (out_oom && *out_oom) return RUSH_VAL_NULL;
            proto.fn_val = deep_clone_rec(dst, proto.fn_val, memo, out_oom);
            if (out_oom && *out_oom) return RUSH_VAL_NULL;
            return rush_make_seq(dst, proto, out_oom);
        }
        case OBJ_ARENA: {
            const RushObjArena *src = (const RushObjArena *)o;
            return rush_make_arena(dst, src->name, src->max_cells, src->persistent, src->allow_escape, out_oom);
        }
        case OBJ_TASK:
            return rush_make_task(dst, ((const RushObjTask *)o)->task, out_oom);
        case OBJ_CHANNEL:
            return rush_make_channel(dst, ((const RushObjChannel *)o)->ch, out_oom);
        default:
            return RUSH_VAL_NULL;
    }
}

RushVal rush_val_deep_clone(RushHeap *dst, RushVal v, bool *out_oom) {
    if (!rush_is_obj(v)) return v;
    CloneMemo memo = {.entries = NULL, .len = 0, .cap = 16};
    memo.entries = memo.inline_buf;
    RushVal res = deep_clone_rec(dst, v, &memo, out_oom);
    if (memo.entries != memo.inline_buf) free(memo.entries);
    return res;
}

bool rush_as_exact_i64(RushVal v, int64_t *out) {
    if (rush_is_int(v)) {
        *out = rush_as_int(v);
        return true;
    }
    if (rush_is_float(v)) {
        double d = rush_as_float(v);
        if (!isfinite(d) || trunc(d) != d) {
            return false;
        }
        if (d < -9223372036854775808.0 || d >= 9223372036854775808.0) {
            return false;
        }
        *out = (int64_t)d;
        return true;
    }
    return false;
}

bool rush_read_number(RushVal v, double *out) {
    if (rush_is_float(v)) {
        *out = rush_as_float(v);
        return true;
    }
    if (rush_is_int(v)) {
        *out = (double)rush_as_int(v);
        return true;
    }
    return false;
}

bool rush_int_f64_eq(int64_t a, double b) {
    if (!isfinite(b) || trunc(b) != b) {
        return false;
    }
    if (b < -9223372036854775808.0 || b >= 9223372036854775808.0) {
        return false;
    }
    int64_t bi = (int64_t)b;
    return a == bi;
}

int rush_int_f64_cmp(int64_t a, double b) {
    if (isnan(b)) {
        return 2;
    }
    if (b < -9223372036854775808.0) {
        return 1;
    }
    if (b >= 9223372036854775808.0) {
        return -1;
    }
    double bf = floor(b);
    int64_t bi = (int64_t)bf;
    if (a < bi) {
        return -1;
    }
    if (a > bi) {
        return 1;
    }
    if (bf == b) {
        return 0;
    }
    return -1;
}

double rush_exact_remainder(double a, double b) {
    const double EXACT_INTEGER = 9007199254740991.0;
    if (fabs(a) <= EXACT_INTEGER && fabs(b) <= EXACT_INTEGER && b != 0.0 && trunc(a) == a && trunc(b) == b) {
        double r = (double)((int64_t)a % (int64_t)b);
        return copysign(r, a);
    }
    return fmod(a, b);
}

bool rush_values_equal(RushVal a, RushVal b) {
    if (a == b) {
        if (rush_is_float(a)) {
            return !isnan(rush_as_float(a));
        }
        return true;
    }
    if (rush_is_int(a) && rush_is_int(b)) {
        return rush_as_int(a) == rush_as_int(b);
    }
    if (rush_is_float(a) && rush_is_float(b)) {
        return rush_as_float(a) == rush_as_float(b);
    }
    if (rush_is_int(a) && rush_is_float(b)) {
        return rush_int_f64_eq(rush_as_int(a), rush_as_float(b));
    }
    if (rush_is_float(a) && rush_is_int(b)) {
        return rush_int_f64_eq(rush_as_int(b), rush_as_float(a));
    }
    if (!rush_is_obj(a) || !rush_is_obj(b)) {
        return false;
    }
    RushObj *oa = rush_as_obj(a);
    RushObj *ob = rush_as_obj(b);
    if (oa->kind != ob->kind) {
        return false;
    }
    switch ((RushObjKind)oa->kind) {
        case OBJ_STR: {
            const RushObjStr *sa = (const RushObjStr *)oa;
            const RushObjStr *sb = (const RushObjStr *)ob;
            return sa->len == sb->len && sa->hash == sb->hash && memcmp(sa->data, sb->data, sa->len) == 0;
        }
        case OBJ_VEC: {
            const RushObjVec *va = (const RushObjVec *)oa;
            const RushObjVec *vb = (const RushObjVec *)ob;
            if (va->vec.dim != vb->vec.dim) {
                return false;
            }
            for (uint32_t i = 0; i < va->vec.dim; i++) {
                if (va->vec.v[i] != vb->vec.v[i]) {
                    return false;
                }
            }
            return true;
        }
        case OBJ_MAT4: {
            const RushObjMat4 *ma = (const RushObjMat4 *)oa;
            const RushObjMat4 *mb = (const RushObjMat4 *)ob;
            for (size_t i = 0; i < 16; i++) {
                if (ma->mat.m[i] != mb->mat.m[i]) {
                    return false;
                }
            }
            return true;
        }
        case OBJ_LIST: {
            const RushObjList *la = (const RushObjList *)oa;
            const RushObjList *lb = (const RushObjList *)ob;
            if (la->len != lb->len) {
                return false;
            }
            for (size_t i = 0; i < la->len; i++) {
                if (!rush_values_equal(la->items[i], lb->items[i])) {
                    return false;
                }
            }
            return true;
        }
        case OBJ_TUPLE: {
            const RushObjTuple *ta = (const RushObjTuple *)oa;
            const RushObjTuple *tb = (const RushObjTuple *)ob;
            if (ta->len != tb->len) {
                return false;
            }
            for (size_t i = 0; i < ta->len; i++) {
                if (!rush_values_equal(ta->items[i], tb->items[i])) {
                    return false;
                }
            }
            return true;
        }
        case OBJ_RECORD: {
            const RushObjRecord *ra = (const RushObjRecord *)oa;
            const RushObjRecord *rb = (const RushObjRecord *)ob;
            if (ra->len != rb->len) {
                return false;
            }
            for (size_t i = 0; i < ra->len; i++) {
                RushVal other = RUSH_VAL_NULL;
                if (!rush_record_get(rb, ra->entries[i].key, &other)) {
                    return false;
                }
                if (!rush_values_equal(ra->entries[i].val, other)) {
                    return false;
                }
            }
            return true;
        }
        case OBJ_STRUCT: {
            const RushObjStruct *sa = (const RushObjStruct *)oa;
            const RushObjStruct *sb = (const RushObjStruct *)ob;
            if (strcmp(sa->type_name, sb->type_name) != 0 || sa->len != sb->len) {
                return false;
            }
            for (size_t i = 0; i < sa->len; i++) {
                if (!rush_values_equal(sa->values[i], sb->values[i])) {
                    return false;
                }
            }
            return true;
        }
        case OBJ_VARIANT: {
            const RushObjVariant *va = (const RushObjVariant *)oa;
            const RushObjVariant *vb = (const RushObjVariant *)ob;
            if (strcmp(va->tag, vb->tag) != 0 || va->len != vb->len) {
                return false;
            }
            for (size_t i = 0; i < va->len; i++) {
                if (!rush_values_equal(va->items[i], vb->items[i])) {
                    return false;
                }
            }
            return true;
        }
        default:
            return false;
    }
}

size_t rush_utf8_scalar_len(const char *s, size_t byte_len) {
    size_t i = 0;
    size_t count = 0;
#if RUSH_ARCH_ARM64
    uint8x16_t thresh = vdupq_n_u8(0x80);
    uint8x16_t cont = vdupq_n_u8(0xC0);
    while (i + 16 <= byte_len) {
        uint8x16_t v = vld1q_u8((const uint8_t *)(s + i));
        uint8x16_t is_lead = vtstq_u8(vcgtq_u8(v, cont), vdupq_n_u8(0xFF));
        (void)thresh;
        (void)is_lead;
        /* Count bytes where (byte & 0xC0) != 0x80 */
        uint8x16_t masked = vandq_u8(v, cont);
        uint8x16_t is_cont = vceqq_u8(masked, thresh);
        uint8x16_t ones = vbicq_u8(vdupq_n_u8(1), is_cont);
        count += vaddvq_u8(ones);
        i += 16;
    }
#elif RUSH_ARCH_X64
    __m256i mask_c0 = _mm256_set1_epi8((char)0xC0);
    __m256i mask_80 = _mm256_set1_epi8((char)0x80);
    while (i + 32 <= byte_len) {
        __m256i v = _mm256_loadu_si256((const __m256i *)(const void *)(s + i));
        __m256i is_cont = _mm256_cmpeq_epi8(_mm256_and_si256(v, mask_c0), mask_80);
        uint32_t cont_bits = (uint32_t)_mm256_movemask_epi8(is_cont);
        count += 32u - (size_t)_mm_popcnt_u32(cont_bits);
        i += 32;
    }
#endif
    while (i < byte_len) {
        if (((uint8_t)s[i] & 0xC0u) != 0x80u) {
            count++;
        }
        i++;
    }
    return count;
}

static const char *const k_builtin_names[BUILTIN_COUNT_ENUM] = {
    [BUILTIN_SIN] = "sin",
    [BUILTIN_COS] = "cos",
    [BUILTIN_SQRT] = "sqrt",
    [BUILTIN_ABS] = "abs",
    [BUILTIN_FLOOR] = "floor",
    [BUILTIN_CEIL] = "ceil",
    [BUILTIN_ROUND] = "round",
    [BUILTIN_MIN] = "min",
    [BUILTIN_MAX] = "max",
    [BUILTIN_POW] = "pow",
    [BUILTIN_DEG] = "deg",
    [BUILTIN_RAD] = "rad",
    [BUILTIN_CLAMP] = "clamp",
    [BUILTIN_LERP] = "lerp",
    [BUILTIN_SMOOTHSTEP] = "smoothstep",
    [BUILTIN_VEC2] = "vec2",
    [BUILTIN_VEC3] = "vec3",
    [BUILTIN_VEC4] = "vec4",
    [BUILTIN_DOT] = "dot",
    [BUILTIN_CROSS] = "cross",
    [BUILTIN_LENGTH] = "length",
    [BUILTIN_NORMALIZE] = "normalize",
    [BUILTIN_TRANSLATION] = "translation",
    [BUILTIN_SCALING] = "scaling",
    [BUILTIN_ROT_X] = "rot_x",
    [BUILTIN_ROT_Y] = "rot_y",
    [BUILTIN_ROT_Z] = "rot_z",
    [BUILTIN_TRANSFORM_POINT] = "transform_point",
    [BUILTIN_TRANSFORM_VEC] = "transform_vec",
    [BUILTIN_INT] = "int",
    [BUILTIN_FLOAT] = "float",
    [BUILTIN_STR] = "str",
    [BUILTIN_BOOL] = "bool",
    [BUILTIN_TYPEOF] = "typeof",
    [BUILTIN_LEN] = "len",
    [BUILTIN_GET] = "get",
    [BUILTIN_PUSH] = "push",
    [BUILTIN_POP] = "pop",
    [BUILTIN_SLICE] = "slice",
    [BUILTIN_KEYS] = "keys",
    [BUILTIN_VALUES] = "values",
    [BUILTIN_RANGE] = "range",
    [BUILTIN_RANGE_ITER] = "range_iter",
    [BUILTIN_MAP] = "map",
    [BUILTIN_FILTER] = "filter",
    [BUILTIN_FLAT_MAP] = "flat_map",
    [BUILTIN_FOLD] = "fold",
    [BUILTIN_SUM] = "sum",
    [BUILTIN_COUNT] = "count",
    [BUILTIN_TAKE] = "take",
    [BUILTIN_SKIP] = "skip",
    [BUILTIN_ZIP] = "zip",
    [BUILTIN_ALL] = "all",
    [BUILTIN_ANY] = "any",
    [BUILTIN_TO_LIST] = "toList",
    [BUILTIN_SOME] = "Some",
    [BUILTIN_NONE] = "None",
    [BUILTIN_OK] = "Ok",
    [BUILTIN_ERR] = "Err",
    [BUILTIN_ASSERT] = "assert",
    [BUILTIN_PRINT] = "print",
    [BUILTIN_ARENA] = "arena",
    [BUILTIN_ARENA_RUN] = "arena_run",
    [BUILTIN_POPCNT] = "popcnt",
    [BUILTIN_CLZ] = "clz",
    [BUILTIN_CTZ] = "ctz",
    [BUILTIN_BIT_AND] = "bit_and",
    [BUILTIN_BIT_OR] = "bit_or",
    [BUILTIN_BIT_XOR] = "bit_xor",
    [BUILTIN_BIT_NOT] = "bit_not",
    [BUILTIN_BIT_SHL] = "bit_shl",
    [BUILTIN_BIT_SHR] = "bit_shr",
    [BUILTIN_TASK_ALL] = "task_all",
    [BUILTIN_TASK_RACE] = "task_race",
    [BUILTIN_PAR_MAP] = "par_map",
    [BUILTIN_PAR_SUM] = "par_sum",
    [BUILTIN_PAR_COUNT] = "par_count",
    [BUILTIN_PAR_FOLD] = "par_fold",
    [BUILTIN_PAR_FOR] = "par_for",
    [BUILTIN_CHAN] = "chan",
    [BUILTIN_SEND] = "send",
    [BUILTIN_RECV] = "recv",
    [BUILTIN_TRY_RECV] = "try_recv",
    [BUILTIN_CLOSE] = "close",
    [BUILTIN_NUM_THREADS] = "num_threads",
};

const char *rush_builtin_name(RushBuiltinId id) {
    if (id < BUILTIN_COUNT_ENUM) {
        return k_builtin_names[id];
    }
    return "<builtin>";
}

bool rush_builtin_from_name(const char *name, size_t len, RushBuiltinId *out) {
    /* Alias degrees() == deg() */
    if (len == 7 && memcmp(name, "degrees", 7) == 0) {
        *out = BUILTIN_DEG;
        return true;
    }
    if (len == 7 && memcmp(name, "radians", 7) == 0) {
        *out = BUILTIN_RAD;
        return true;
    }
    if (len == 7 && memcmp(name, "to_list", 7) == 0) {
        *out = BUILTIN_TO_LIST;
        return true;
    }
    for (int i = 0; i < BUILTIN_COUNT_ENUM; i++) {
        const char *bn = k_builtin_names[i];
        if (bn && strlen(bn) == len && memcmp(bn, name, len) == 0) {
            *out = (RushBuiltinId)i;
            return true;
        }
    }
    return false;
}

typedef struct StrBuf {
    char *data;
    size_t len;
    size_t cap;
} StrBuf;

static void sb_append(StrBuf *sb, const char *s, size_t n) {
    if (sb->len + n + 1 > sb->cap) {
        size_t next = sb->cap ? sb->cap * 2 : 64;
        while (next < sb->len + n + 1) {
            next *= 2;
        }
        sb->data = realloc(sb->data, next);
        sb->cap = next;
    }
    memcpy(sb->data + sb->len, s, n);
    sb->len += n;
    sb->data[sb->len] = '\0';
}

static void sb_append_cstr(StrBuf *sb, const char *s) {
    sb_append(sb, s, strlen(s));
}

static void format_into(StrBuf *sb, RushVal v, int depth) {
    if (depth > 32) {
        sb_append_cstr(sb, "<...>");
        return;
    }
    if (rush_is_null(v)) {
        sb_append_cstr(sb, "null");
    } else if (rush_is_bool(v)) {
        sb_append_cstr(sb, rush_as_bool(v) ? "true" : "false");
    } else if (rush_is_int(v)) {
        char buf[32];
        snprintf(buf, sizeof(buf), "%lld", (long long)rush_as_int(v));
        sb_append_cstr(sb, buf);
    } else if (rush_is_float(v)) {
        char buf[64];
        double d = rush_as_float(v);
        if (d == 0.0) {
            d = 0.0;
        }
        snprintf(buf, sizeof(buf), "%.15g", d);
        sb_append_cstr(sb, buf);
    } else if (rush_is_builtin(v)) {
        sb_append_cstr(sb, "<builtin ");
        sb_append_cstr(sb, rush_builtin_name(rush_as_builtin(v)));
        sb_append_cstr(sb, ">");
    } else if (rush_is_obj(v)) {
        RushObj *o = rush_as_obj(v);
        switch ((RushObjKind)o->kind) {
            case OBJ_INT64: {
                char buf[32];
                snprintf(buf, sizeof(buf), "%lld", (long long)((RushObjInt64 *)o)->value);
                sb_append_cstr(sb, buf);
                break;
            }
            case OBJ_STR: {
                RushObjStr *s = (RushObjStr *)o;
                sb_append(sb, s->data, s->len);
                break;
            }
            case OBJ_VEC: {
                RushObjVec *vec = (RushObjVec *)o;
                char hdr[16];
                snprintf(hdr, sizeof(hdr), "vec%u(", vec->vec.dim);
                sb_append_cstr(sb, hdr);
                for (uint32_t i = 0; i < vec->vec.dim; i++) {
                    if (i > 0) {
                        sb_append_cstr(sb, ", ");
                    }
                    char buf[64];
                    snprintf(buf, sizeof(buf), "%.15g", vec->vec.v[i]);
                    sb_append_cstr(sb, buf);
                }
                sb_append_cstr(sb, ")");
                break;
            }
            case OBJ_LIST: {
                RushObjList *l = (RushObjList *)o;
                sb_append_cstr(sb, "[");
                for (size_t i = 0; i < l->len; i++) {
                    if (i > 0) {
                        sb_append_cstr(sb, ", ");
                    }
                    format_into(sb, l->items[i], depth + 1);
                }
                sb_append_cstr(sb, "]");
                break;
            }
            case OBJ_TUPLE: {
                RushObjTuple *t = (RushObjTuple *)o;
                sb_append_cstr(sb, "(");
                for (size_t i = 0; i < t->len; i++) {
                    if (i > 0) {
                        sb_append_cstr(sb, ", ");
                    }
                    format_into(sb, t->items[i], depth + 1);
                }
                if (t->len == 1) {
                    sb_append_cstr(sb, ",");
                }
                sb_append_cstr(sb, ")");
                break;
            }
            case OBJ_RECORD: {
                RushObjRecord *r = (RushObjRecord *)o;
                sb_append_cstr(sb, "{");
                for (size_t i = 0; i < r->len; i++) {
                    if (i > 0) {
                        sb_append_cstr(sb, ", ");
                    }
                    sb_append_cstr(sb, r->entries[i].key);
                    sb_append_cstr(sb, ": ");
                    format_into(sb, r->entries[i].val, depth + 1);
                }
                sb_append_cstr(sb, "}");
                break;
            }
            case OBJ_STRUCT: {
                RushObjStruct *st = (RushObjStruct *)o;
                sb_append_cstr(sb, st->type_name);
                sb_append_cstr(sb, " { ");
                for (size_t i = 0; i < st->len; i++) {
                    if (i > 0) {
                        sb_append_cstr(sb, ", ");
                    }
                    sb_append_cstr(sb, st->fields[i]);
                    sb_append_cstr(sb, ": ");
                    format_into(sb, st->values[i], depth + 1);
                }
                sb_append_cstr(sb, " }");
                break;
            }
            case OBJ_VARIANT: {
                RushObjVariant *var = (RushObjVariant *)o;
                sb_append_cstr(sb, var->tag);
                sb_append_cstr(sb, "(");
                for (size_t i = 0; i < var->len; i++) {
                    if (i > 0) {
                        sb_append_cstr(sb, ", ");
                    }
                    format_into(sb, var->items[i], depth + 1);
                }
                sb_append_cstr(sb, ")");
                break;
            }
            case OBJ_CLOSURE:
                sb_append_cstr(sb, "<fn>");
                break;
            case OBJ_SEQ:
                sb_append_cstr(sb, "<sequence>");
                break;
            case OBJ_ARENA:
                sb_append_cstr(sb, "<arena>");
                break;
            case OBJ_MAT4:
                sb_append_cstr(sb, "<mat4>");
                break;
            case OBJ_TASK:
                sb_append_cstr(sb, "<task>");
                break;
            case OBJ_CHANNEL:
                sb_append_cstr(sb, "<channel>");
                break;
            default:
                sb_append_cstr(sb, "<object>");
                break;
        }
    }
}

char *rush_format_val(RushVal v) {
    StrBuf sb = {.data = NULL, .len = 0, .cap = 0};
    sb_append(&sb, "", 0);
    format_into(&sb, v, 0);
    return sb.data;
}

RushResult rush_val_to_result(RushVal v) {
    RushResult r = {.ok = true, .kind = RUSH_KIND_OTHER};
    r.formatted = rush_format_val(v);
    if (rush_is_null(v)) {
        r.kind = RUSH_KIND_NULL;
    } else if (rush_is_bool(v)) {
        r.kind = RUSH_KIND_BOOL;
        r.as_bool = rush_as_bool(v);
    } else if (rush_is_int(v)) {
        r.kind = RUSH_KIND_INT;
        r.as_int = rush_as_int(v);
        r.as_float = (double)r.as_int;
    } else if (rush_is_float(v)) {
        r.kind = RUSH_KIND_FLOAT;
        r.as_float = rush_as_float(v);
    } else if (rush_is_obj_kind(v, OBJ_VEC)) {
        RushObjVec *vec = (RushObjVec *)rush_as_obj(v);
        r.kind = vec->vec.dim == 2 ? RUSH_KIND_VEC2
               : vec->vec.dim == 3 ? RUSH_KIND_VEC3
                                   : RUSH_KIND_VEC4;
        memcpy(r.vec, vec->vec.v, sizeof(r.vec));
    } else if (rush_is_obj_kind(v, OBJ_MAT4)) {
        r.kind = RUSH_KIND_MAT4;
    } else if (rush_is_obj_kind(v, OBJ_STR)) {
        r.kind = RUSH_KIND_STRING;
    }
    return r;
}

void rush_result_free(RushResult *res) {
    if (!res) {
        return;
    }
    free(res->formatted);
    free(res->error);
    res->formatted = NULL;
    res->error = NULL;
}
