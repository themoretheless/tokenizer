#ifndef RUSH_RUNTIME_H
#define RUSH_RUNTIME_H

#include "value.h"

#include <stdatomic.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#if defined(__x86_64__)
#include <immintrin.h>
#endif

static inline void rush_cpu_relax(void) {
#if defined(__aarch64__)
    __asm__ volatile("yield" ::: "memory");
#elif defined(__x86_64__)
    _mm_pause();
#else
    __asm__ volatile("" ::: "memory");
#endif
}

typedef void (*RushJobFn)(void *arg);

typedef struct RushTaskGroup {
    alignas(64) _Atomic bool cancelled;
    _Atomic uint32_t active_tasks;
    _Atomic(void *) jit_cleanup_head;
    const _Atomic bool *parent_cancel;
} RushTaskGroup;

void rush_group_init(RushTaskGroup *g, const _Atomic bool *parent_cancel);
void rush_group_task_begin(RushTaskGroup *g);
void rush_group_task_end(RushTaskGroup *g);
void rush_group_cancel(RushTaskGroup *g);
bool rush_group_is_cancelled(const RushTaskGroup *g);
void rush_group_drain(RushTaskGroup *g);

void rush_pool_submit(RushJobFn fn, void *arg);
bool rush_pool_help_one(void);
void rush_pool_shutdown(void);

typedef enum RushChanStatus {
    RUSH_CHAN_OK = 0,
    RUSH_CHAN_CLOSED = 1,
    RUSH_CHAN_EMPTY = 2,
    RUSH_CHAN_CANCELLED = 3,
    RUSH_CHAN_OOM = 4,
} RushChanStatus;

typedef struct RushChanMsg {
    RushHeap heap;
    RushVal val;
} RushChanMsg;

typedef struct RushChannel RushChannel;

RushChannel *rush_chan_create(size_t capacity);
void rush_chan_retain(RushChannel *ch);
void rush_chan_release(RushChannel *ch);
void rush_chan_close(RushChannel *ch);

RushChanStatus rush_chan_send(
    RushChannel *ch,
    RushVal val,
    const _Atomic bool *cancel_a,
    const _Atomic bool *cancel_b
);

RushChanStatus rush_chan_recv(
    RushChannel *ch,
    RushHeap *dst_heap,
    RushVal *out_val,
    const _Atomic bool *cancel_a,
    const _Atomic bool *cancel_b,
    bool block
);

/* Task refcounting declared here and implemented in vm.c for OBJ_TASK cleanup */
typedef struct RushVmTask RushVmTask;
void rush_vm_task_retain(RushVmTask *t);
void rush_vm_task_release(RushVmTask *t);

#endif /* RUSH_RUNTIME_H */
