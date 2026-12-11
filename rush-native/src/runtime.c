#include "runtime.h"
#include "rush.h"

#include <pthread.h>
#include <sched.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

#if defined(__APPLE__) && defined(__aarch64__)
#include <pthread.h>
#endif

#define RUSH_MAX_WORKERS 32u
#define RUSH_DEQUE_CAP   4096u
#define RUSH_DEQUE_MASK  (RUSH_DEQUE_CAP - 1u)
#define RUSH_GLOBAL_CAP  16384u
#define RUSH_GLOBAL_MASK (RUSH_GLOBAL_CAP - 1u)

typedef struct RushJob {
    RushJobFn fn;
    void *arg;
} RushJob;

typedef struct RushWorkDeque {
    alignas(64) _Atomic int64_t top;
    alignas(64) _Atomic int64_t bottom;
    RushJob buffer[RUSH_DEQUE_CAP];
} RushWorkDeque;

typedef struct RushWorker {
    pthread_t thread;
    uint32_t id;
    RushWorkDeque deque;
} RushWorker;

typedef struct RushGlobalQueue {
    pthread_mutex_t mu;
    pthread_cond_t cv;
    RushJob *buf;
    size_t cap;
    size_t head;
    size_t tail;
    size_t len;
    _Atomic size_t approx_len;
} RushGlobalQueue;

typedef struct RushPool {
    pthread_once_t once;
    uint32_t num_workers;
    _Atomic bool stop;
    _Atomic uint32_t sleeping_workers;
    RushWorker workers[RUSH_MAX_WORKERS];
    RushGlobalQueue global;
} RushPool;

static _Atomic uint32_t g_configured_threads = 0;
static RushPool g_pool = {.once = PTHREAD_ONCE_INIT};
static _Thread_local int32_t tls_worker_id = -1;
static _Atomic bool g_atexit_registered = false;

static bool deque_push(RushWorkDeque *q, RushJob job) {
    int64_t b = atomic_load_explicit(&q->bottom, memory_order_relaxed);
    int64_t t = atomic_load_explicit(&q->top, memory_order_acquire);
    if (b - t >= (int64_t)RUSH_DEQUE_CAP) {
        return false;
    }
    q->buffer[(size_t)b & RUSH_DEQUE_MASK] = job;
    atomic_thread_fence(memory_order_release);
    atomic_store_explicit(&q->bottom, b + 1, memory_order_relaxed);
    return true;
}

static bool deque_pop(RushWorkDeque *q, RushJob *out) {
    int64_t b = atomic_load_explicit(&q->bottom, memory_order_relaxed) - 1;
    atomic_store_explicit(&q->bottom, b, memory_order_relaxed);
    atomic_thread_fence(memory_order_seq_cst);
    int64_t t = atomic_load_explicit(&q->top, memory_order_relaxed);
    if (t <= b) {
        RushJob job = q->buffer[(size_t)b & RUSH_DEQUE_MASK];
        if (t == b) {
            if (!atomic_compare_exchange_strong_explicit(
                    &q->top, &t, t + 1,
                    memory_order_seq_cst, memory_order_relaxed)) {
                atomic_store_explicit(&q->bottom, b + 1, memory_order_relaxed);
                return false;
            }
            atomic_store_explicit(&q->bottom, b + 1, memory_order_relaxed);
        }
        *out = job;
        return true;
    }
    atomic_store_explicit(&q->bottom, b + 1, memory_order_relaxed);
    return false;
}

static bool deque_steal(RushWorkDeque *q, RushJob *out) {
    int64_t t = atomic_load_explicit(&q->top, memory_order_acquire);
    atomic_thread_fence(memory_order_seq_cst);
    int64_t b = atomic_load_explicit(&q->bottom, memory_order_acquire);
    if (t < b) {
        RushJob job = q->buffer[(size_t)t & RUSH_DEQUE_MASK];
        if (atomic_compare_exchange_strong_explicit(
                &q->top, &t, t + 1,
                memory_order_seq_cst, memory_order_relaxed)) {
            *out = job;
            return true;
        }
    }
    return false;
}

static void global_push(RushGlobalQueue *gq, RushJob job) {
    pthread_mutex_lock(&gq->mu);
    if (gq->len == gq->cap) {
        size_t new_cap = gq->cap ? gq->cap * 2u : 1024u;
        RushJob *nb = malloc(new_cap * sizeof(RushJob));
        for (size_t i = 0; i < gq->len; i++) {
            nb[i] = gq->buf[(gq->head + i) % gq->cap];
        }
        free(gq->buf);
        gq->buf = nb;
        gq->cap = new_cap;
        gq->head = 0;
        gq->tail = gq->len;
    }
    gq->buf[gq->tail] = job;
    gq->tail = (gq->tail + 1u) % gq->cap;
    gq->len++;
    atomic_store_explicit(&gq->approx_len, gq->len, memory_order_release);
    pthread_cond_signal(&gq->cv);
    pthread_mutex_unlock(&gq->mu);
}

static bool global_pop(RushGlobalQueue *gq, RushJob *out) {
    if (atomic_load_explicit(&gq->approx_len, memory_order_acquire) == 0) return false;
    pthread_mutex_lock(&gq->mu);
    if (gq->len == 0) {
        pthread_mutex_unlock(&gq->mu);
        return false;
    }
    *out = gq->buf[gq->head];
    gq->head = (gq->head + 1u) % gq->cap;
    gq->len--;
    atomic_store_explicit(&gq->approx_len, gq->len, memory_order_release);
    pthread_mutex_unlock(&gq->mu);
    return true;
}

static bool pool_any_work_hint(void) {
    if (atomic_load_explicit(&g_pool.global.approx_len, memory_order_acquire) > 0) return true;
    for (uint32_t i = 0; i < g_pool.num_workers; i++) {
        RushWorkDeque *dq = &g_pool.workers[i].deque;
        int64_t t = atomic_load_explicit(&dq->top, memory_order_relaxed);
        int64_t b = atomic_load_explicit(&dq->bottom, memory_order_relaxed);
        if (b > t) return true;
    }
    return false;
}

static bool pool_fetch_job(int32_t self_id, RushJob *out) {
    if (self_id >= 0 && (uint32_t)self_id < g_pool.num_workers) {
        if (deque_pop(&g_pool.workers[self_id].deque, out)) {
            return true;
        }
    }
    if (global_pop(&g_pool.global, out)) {
        return true;
    }
    uint32_t n = g_pool.num_workers;
    uint32_t start = (self_id >= 0) ? (uint32_t)(self_id + 1) : 0u;
    for (uint32_t off = 0; off < n; off++) {
        uint32_t idx = (start + off) % n;
        if ((int32_t)idx == self_id) continue;
        if (deque_steal(&g_pool.workers[idx].deque, out)) {
            return true;
        }
    }
    return false;
}

static void *worker_main(void *arg) {
    RushWorker *w = (RushWorker *)arg;
    tls_worker_id = (int32_t)w->id;

#if defined(__APPLE__) && defined(__aarch64__)
    /* Required on Apple Silicon so worker threads can execute MAP_JIT machine code concurrently */
    pthread_jit_write_protect_np(1);
#endif

    for (;;) {
        if (atomic_load_explicit(&g_pool.stop, memory_order_acquire)) {
            break;
        }
        RushJob job;
        if (pool_fetch_job(tls_worker_id, &job)) {
            job.fn(job.arg);
            continue;
        }

        /* Brief spin before parking so parallel bursts stay sub-microsecond responsive */
        bool found = false;
        for (int spin = 0; spin < 64; spin++) {
            rush_cpu_relax();
            if (atomic_load_explicit(&g_pool.stop, memory_order_acquire)) break;
            if (pool_fetch_job(tls_worker_id, &job)) {
                found = true;
                break;
            }
        }
        if (found) {
            job.fn(job.arg);
            continue;
        }

        pthread_mutex_lock(&g_pool.global.mu);
        atomic_fetch_add_explicit(&g_pool.sleeping_workers, 1u, memory_order_seq_cst);
        atomic_thread_fence(memory_order_seq_cst);
        while (!atomic_load_explicit(&g_pool.stop, memory_order_acquire) &&
               !pool_any_work_hint()) {
            pthread_cond_wait(&g_pool.global.cv, &g_pool.global.mu);
        }
        atomic_fetch_sub_explicit(&g_pool.sleeping_workers, 1u, memory_order_relaxed);
        pthread_mutex_unlock(&g_pool.global.mu);
    }
    return NULL;
}

static uint32_t detect_worker_count(void) {
    uint32_t req = atomic_load_explicit(&g_configured_threads, memory_order_acquire);
    if (req == 0) {
        const char *env = getenv("RUSH_THREADS");
        if (env && *env) {
            long parsed = strtol(env, NULL, 10);
            if (parsed > 0) req = (uint32_t)parsed;
        }
    }
    if (req == 0) {
        long ncpu = sysconf(_SC_NPROCESSORS_ONLN);
        req = (ncpu > 0) ? (uint32_t)ncpu : 4u;
    }
    if (req < 2u) req = 2u;
    if (req > RUSH_MAX_WORKERS) req = RUSH_MAX_WORKERS;
    return req;
}

static void pool_init_once(void) {
    pthread_mutex_init(&g_pool.global.mu, NULL);
    pthread_cond_init(&g_pool.global.cv, NULL);
    g_pool.global.cap = 1024u;
    g_pool.global.buf = malloc(g_pool.global.cap * sizeof(RushJob));
    g_pool.global.head = 0;
    g_pool.global.tail = 0;
    g_pool.global.len = 0;
    atomic_init(&g_pool.global.approx_len, 0);
    atomic_store(&g_pool.stop, false);
    atomic_store(&g_pool.sleeping_workers, 0);

    uint32_t nw = detect_worker_count();
    g_pool.num_workers = nw;
    for (uint32_t i = 0; i < nw; i++) {
        g_pool.workers[i].id = i;
        atomic_init(&g_pool.workers[i].deque.top, 0);
        atomic_init(&g_pool.workers[i].deque.bottom, 0);
    }
    for (uint32_t i = 0; i < nw; i++) {
        pthread_create(&g_pool.workers[i].thread, NULL, worker_main, &g_pool.workers[i]);
    }
    if (!atomic_exchange(&g_atexit_registered, true)) {
        atexit(rush_pool_shutdown);
    }
}

static void ensure_pool(void) {
    pthread_once(&g_pool.once, pool_init_once);
}

void rush_runtime_set_threads(uint32_t num_threads) {
    if (num_threads < 1u) num_threads = 1u;
    if (num_threads > RUSH_MAX_WORKERS) num_threads = RUSH_MAX_WORKERS;
    atomic_store_explicit(&g_configured_threads, num_threads, memory_order_release);
}

uint32_t rush_runtime_num_threads(void) {
    return detect_worker_count();
}

void rush_pool_shutdown(void) {
    if (g_pool.num_workers == 0) return;
    if (atomic_exchange(&g_pool.stop, true)) return;
    pthread_mutex_lock(&g_pool.global.mu);
    pthread_cond_broadcast(&g_pool.global.cv);
    pthread_mutex_unlock(&g_pool.global.mu);
    for (uint32_t i = 0; i < g_pool.num_workers; i++) {
        pthread_join(g_pool.workers[i].thread, NULL);
    }
    free(g_pool.global.buf);
    g_pool.global.buf = NULL;
    pthread_cond_destroy(&g_pool.global.cv);
    pthread_mutex_destroy(&g_pool.global.mu);
    g_pool.num_workers = 0;
}

static void pool_wake_one_if_sleeping(void) {
    atomic_thread_fence(memory_order_seq_cst);
    if (atomic_load_explicit(&g_pool.sleeping_workers, memory_order_acquire) > 0) {
        pthread_mutex_lock(&g_pool.global.mu);
        pthread_cond_signal(&g_pool.global.cv);
        pthread_mutex_unlock(&g_pool.global.mu);
    }
}

void rush_pool_submit(RushJobFn fn, void *arg) {
    ensure_pool();
    RushJob job = {.fn = fn, .arg = arg};
    int32_t wid = tls_worker_id;
    if (wid >= 0 && (uint32_t)wid < g_pool.num_workers) {
        if (deque_push(&g_pool.workers[wid].deque, job)) {
            pool_wake_one_if_sleeping();
            return;
        }
    }
    global_push(&g_pool.global, job);
}

bool rush_pool_help_one(void) {
    ensure_pool();
    RushJob job;
    if (pool_fetch_job(tls_worker_id, &job)) {
        job.fn(job.arg);
        return true;
    }
    return false;
}

/* ---------------- Structured Task Groups ---------------- */

void rush_group_init(RushTaskGroup *g, const _Atomic bool *parent_cancel) {
    atomic_init(&g->cancelled, false);
    atomic_init(&g->active_tasks, 0);
    atomic_init(&g->jit_cleanup_head, NULL);
    g->parent_cancel = parent_cancel;
}

void rush_group_task_begin(RushTaskGroup *g) {
    if (!g) return;
    atomic_fetch_add_explicit(&g->active_tasks, 1u, memory_order_relaxed);
}

void rush_group_task_end(RushTaskGroup *g) {
    if (!g) return;
    atomic_fetch_sub_explicit(&g->active_tasks, 1u, memory_order_release);
}

void rush_group_cancel(RushTaskGroup *g) {
    if (!g) return;
    atomic_store_explicit(&g->cancelled, true, memory_order_release);
}

bool rush_group_is_cancelled(const RushTaskGroup *g) {
    if (!g) return false;
    if (atomic_load_explicit(&g->cancelled, memory_order_acquire)) return true;
    if (g->parent_cancel && atomic_load_explicit(g->parent_cancel, memory_order_acquire)) return true;
    return false;
}

void rush_group_drain(RushTaskGroup *g) {
    if (!g) return;
    while (atomic_load_explicit(&g->active_tasks, memory_order_acquire) > 0) {
        if (!rush_pool_help_one()) {
            rush_cpu_relax();
        }
    }
}

/* ---------------- Lock-Free Bounded MPMC Channel (Vyukov) ---------------- */

typedef struct RushChannelSlot {
    alignas(64) _Atomic size_t seq;
    RushChanMsg msg;
} RushChannelSlot;

struct RushChannel {
    alignas(64) _Atomic size_t enqueue_pos;
    alignas(64) _Atomic size_t dequeue_pos;
    alignas(64) _Atomic uint32_t refs;
    _Atomic bool closed;
    size_t cap;
    size_t mask;
    RushChannelSlot *slots;
};

static size_t next_pow2(size_t n) {
    size_t p = 2u;
    while (p < n && p < 65536u) p <<= 1u;
    return p;
}

RushChannel *rush_chan_create(size_t capacity) {
    size_t cap = next_pow2(capacity < 2u ? 2u : capacity);
    RushChannel *ch = aligned_alloc(64, ((sizeof(RushChannel) + 63u) / 64u) * 64u);
    memset(ch, 0, sizeof(RushChannel));
    ch->cap = cap;
    ch->mask = cap - 1u;
    size_t slots_bytes = cap * sizeof(RushChannelSlot);
    slots_bytes = ((slots_bytes + 63u) / 64u) * 64u;
    ch->slots = aligned_alloc(64, slots_bytes);
    memset(ch->slots, 0, cap * sizeof(RushChannelSlot));
    for (size_t i = 0; i < cap; i++) {
        atomic_init(&ch->slots[i].seq, i);
    }
    atomic_init(&ch->enqueue_pos, 0);
    atomic_init(&ch->dequeue_pos, 0);
    atomic_init(&ch->refs, 1u);
    atomic_init(&ch->closed, false);
    return ch;
}

void rush_chan_retain(RushChannel *ch) {
    if (!ch) return;
    atomic_fetch_add_explicit(&ch->refs, 1u, memory_order_relaxed);
}

void rush_chan_release(RushChannel *ch) {
    if (!ch) return;
    if (atomic_fetch_sub_explicit(&ch->refs, 1u, memory_order_acq_rel) != 1u) {
        return;
    }
    /* Clean up any remaining buffered messages before freeing channel */
    size_t dpos = atomic_load_explicit(&ch->dequeue_pos, memory_order_relaxed);
    for (;;) {
        RushChannelSlot *sl = &ch->slots[dpos & ch->mask];
        size_t seq = atomic_load_explicit(&sl->seq, memory_order_acquire);
        if ((intptr_t)seq - (intptr_t)(dpos + 1u) == 0) {
            rush_heap_destroy(&sl->msg.heap);
            dpos++;
        } else {
            break;
        }
    }
    free(ch->slots);
    free(ch);
}

void rush_chan_close(RushChannel *ch) {
    if (!ch) return;
    atomic_store_explicit(&ch->closed, true, memory_order_release);
}

static bool is_cancelled_pair(const _Atomic bool *a, const _Atomic bool *b) {
    return (a && atomic_load_explicit(a, memory_order_acquire)) ||
           (b && atomic_load_explicit(b, memory_order_acquire));
}

RushChanStatus rush_chan_send(
    RushChannel *ch,
    RushVal val,
    const _Atomic bool *cancel_a,
    const _Atomic bool *cancel_b
) {
    if (!ch) return RUSH_CHAN_CLOSED;
    if (atomic_load_explicit(&ch->closed, memory_order_acquire)) return RUSH_CHAN_CLOSED;

    RushChanMsg msg = {.val = RUSH_VAL_NULL};
    rush_heap_init(&msg.heap, 64u * 1024u * 1024u, false);
    bool oom = false;
    msg.val = rush_val_deep_clone(&msg.heap, val, &oom);
    if (oom) {
        rush_heap_destroy(&msg.heap);
        return RUSH_CHAN_OOM;
    }

    for (;;) {
        if (atomic_load_explicit(&ch->closed, memory_order_acquire)) {
            rush_heap_destroy(&msg.heap);
            return RUSH_CHAN_CLOSED;
        }
        if (is_cancelled_pair(cancel_a, cancel_b)) {
            rush_heap_destroy(&msg.heap);
            return RUSH_CHAN_CANCELLED;
        }

        size_t pos = atomic_load_explicit(&ch->enqueue_pos, memory_order_relaxed);
        RushChannelSlot *sl = &ch->slots[pos & ch->mask];
        size_t seq = atomic_load_explicit(&sl->seq, memory_order_acquire);
        intptr_t diff = (intptr_t)seq - (intptr_t)pos;
        if (diff == 0) {
            if (atomic_compare_exchange_weak_explicit(
                    &ch->enqueue_pos, &pos, pos + 1u,
                    memory_order_relaxed, memory_order_relaxed)) {
                sl->msg = msg;
                atomic_store_explicit(&sl->seq, pos + 1u, memory_order_release);
                return RUSH_CHAN_OK;
            }
        } else if (diff < 0) {
            /* Channel full: help run worker jobs (which may include consumers!) */
            if (!rush_pool_help_one()) {
                rush_cpu_relax();
            }
        }
    }
}

RushChanStatus rush_chan_recv(
    RushChannel *ch,
    RushHeap *dst_heap,
    RushVal *out_val,
    const _Atomic bool *cancel_a,
    const _Atomic bool *cancel_b,
    bool block
) {
    if (!ch || !out_val) return RUSH_CHAN_CLOSED;
    for (;;) {
        size_t pos = atomic_load_explicit(&ch->dequeue_pos, memory_order_relaxed);
        RushChannelSlot *sl = &ch->slots[pos & ch->mask];
        size_t seq = atomic_load_explicit(&sl->seq, memory_order_acquire);
        intptr_t diff = (intptr_t)seq - (intptr_t)(pos + 1u);
        if (diff == 0) {
            if (atomic_compare_exchange_weak_explicit(
                    &ch->dequeue_pos, &pos, pos + 1u,
                    memory_order_relaxed, memory_order_relaxed)) {
                RushChanMsg msg = sl->msg;
                memset(&sl->msg, 0, sizeof(sl->msg));
                atomic_store_explicit(&sl->seq, pos + ch->cap, memory_order_release);
                bool oom = false;
                *out_val = rush_val_deep_clone(dst_heap, msg.val, &oom);
                rush_heap_destroy(&msg.heap);
                return oom ? RUSH_CHAN_OOM : RUSH_CHAN_OK;
            }
        } else if (diff < 0) {
            bool is_closed = atomic_load_explicit(&ch->closed, memory_order_acquire);
            if (is_closed) {
                size_t epos = atomic_load_explicit(&ch->enqueue_pos, memory_order_acquire);
                if (epos <= pos) {
                    return RUSH_CHAN_CLOSED;
                }
                /* Producer claimed enqueue_pos before close; wait briefly for store */
                rush_cpu_relax();
                continue;
            }
            if (!block) {
                return RUSH_CHAN_EMPTY;
            }
            if (is_cancelled_pair(cancel_a, cancel_b)) {
                return RUSH_CHAN_CANCELLED;
            }
            if (!rush_pool_help_one()) {
                rush_cpu_relax();
            }
        }
    }
}
