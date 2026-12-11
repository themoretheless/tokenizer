#include "intern.h"

#include <stdlib.h>
#include <string.h>

static void rehash(RushInterner *in, uint32_t new_cap) {
    RushInternEntry *next = calloc(new_cap, sizeof(RushInternEntry));
    uint32_t mask = new_cap - 1;
    for (uint32_t i = 0; i < in->cap; i++) {
        RushInternEntry e = in->entries[i];
        if (!e.str) {
            continue;
        }
        uint32_t idx = (uint32_t)e.hash & mask;
        while (next[idx].str) {
            idx = (idx + 1) & mask;
        }
        next[idx] = e;
    }
    free(in->entries);
    in->entries = next;
    in->cap = new_cap;
}

void rush_interner_init(RushInterner *in) {
    in->cap = 256;
    in->count = 0;
    in->entries = calloc(in->cap, sizeof(RushInternEntry));
}

void rush_interner_free(RushInterner *in) {
    if (!in->entries) {
        return;
    }
    for (uint32_t i = 0; i < in->cap; i++) {
        free(in->entries[i].str);
    }
    free(in->entries);
    in->entries = NULL;
    in->cap = 0;
    in->count = 0;
}

static uint32_t intern_slot(RushInterner *in, const char *s, size_t len) {
    if (!in->entries) {
        rush_interner_init(in);
    }
    if ((in->count + 1) * 10 >= in->cap * 7) {
        rehash(in, in->cap * 2);
    }
    uint64_t h = rush_hw_hash_bytes(s, len);
    uint32_t mask = in->cap - 1;
    uint32_t idx = (uint32_t)h & mask;
    for (;;) {
        RushInternEntry *e = &in->entries[idx];
        if (!e->str) {
            char *copy = malloc(len + 1);
            memcpy(copy, s, len);
            copy[len] = '\0';
            e->hash = h;
            e->len = (uint32_t)len;
            e->str = copy;
            in->count++;
            return idx;
        }
        if (e->hash == h && e->len == len && memcmp(e->str, s, len) == 0) {
            return idx;
        }
        idx = (idx + 1) & mask;
    }
}

const char *rush_intern_n(RushInterner *in, const char *s, size_t len) {
    uint32_t idx = intern_slot(in, s, len);
    return in->entries[idx].str;
}

const char *rush_intern(RushInterner *in, const char *s) {
    return rush_intern_n(in, s, strlen(s));
}

uint32_t rush_intern_id(RushInterner *in, const char *s, size_t len) {
    return intern_slot(in, s, len);
}

const char *rush_intern_from_id(const RushInterner *in, uint32_t id) {
    return (id < in->cap) ? in->entries[id].str : NULL;
}
