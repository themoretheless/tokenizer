#include "defs.inc"

.section __DATA,__data
.p2align 6
_g_pool_state:      .quad 0     // 0=uninit, 1=initing, 2=ready
_g_stop_flag:       .long 0
_g_num_workers:     .long 0
_g_cfg_threads:     .long 0
_g_sleeping:        .long 0
.p2align 3
_g_worker_key:      .quad 0
_g_deques_ptr:      .quad 0
_g_global_buf:      .quad 0
_g_global_head:     .quad 0
_g_global_tail:     .quad 0
_g_global_len:      .quad 0
_g_global_approx:   .quad 0
_g_atexit_done:     .long 0

.p2align 4
_g_worker_threads:  .space (RUSH_MAX_WORKERS * 8)
_g_global_mu:       .space 64
_g_wake_cv:         .space 64

.section __TEXT,__text,regular,pure_instructions
.p2align 2

// Helper macro equivalent note: keep x18 untouched, sp 16-byte aligned.

// bool _rush_deque_push(RushWorkDeque *x0, RushJobFn x1, void *x2)
.globl _rush_deque_push
_rush_deque_push:
    ldr x9, [x0, #DQ_BOT_OFF]
    add x10, x0, #DQ_TOP_OFF
    ldar x11, [x10]
    sub x12, x9, x11
    cmp x12, #RUSH_DEQUE_CAP
    b.hs .Ldq_push_full
    and x13, x9, #RUSH_DEQUE_MASK
    add x14, x0, #DQ_BUF_OFF
    add x14, x14, x13, lsl #4
    stp x1, x2, [x14]
    add x9, x9, #1
    add x15, x0, #DQ_BOT_OFF
    stlr x9, [x15]
    mov x0, #1
    ret
.Ldq_push_full:
    mov x0, #0
    ret

// bool _rush_deque_pop(RushWorkDeque *x0, RushJob *x1_out_16b)
.globl _rush_deque_pop
_rush_deque_pop:
    add x9, x0, #DQ_BOT_OFF
    ldr x10, [x9]
    sub x10, x10, #1            // b = bottom - 1
    str x10, [x9]
    dmb ish
    add x11, x0, #DQ_TOP_OFF
    ldar x12, [x11]             // t = top
    cmp x12, x10
    b.gt .Ldq_pop_empty
    and x13, x10, #RUSH_DEQUE_MASK
    add x14, x0, #DQ_BUF_OFF
    add x14, x14, x13, lsl #4
    ldp x15, x16, [x14]
    b.lt .Ldq_pop_ok
    // t == b: resolve race via ARMv8.1 LSE casal
    mov x17, x12
    add x8, x12, #1
    casal x17, x8, [x11]
    str x8, [x9]                // restore bottom = t + 1
    cmp x17, x12
    b.ne .Ldq_pop_fail
.Ldq_pop_ok:
    stp x15, x16, [x1]
    mov x0, #1
    ret
.Ldq_pop_empty:
    add x10, x10, #1
    str x10, [x9]
.Ldq_pop_fail:
    mov x0, #0
    ret

// bool _rush_deque_steal(RushWorkDeque *x0, RushJob *x1_out_16b)
.globl _rush_deque_steal
_rush_deque_steal:
    add x9, x0, #DQ_TOP_OFF
    ldar x10, [x9]              // t = top
    dmb ish
    add x11, x0, #DQ_BOT_OFF
    ldar x12, [x11]             // b = bottom
    cmp x10, x12
    b.ge .Ldq_steal_fail
    and x13, x10, #RUSH_DEQUE_MASK
    add x14, x0, #DQ_BUF_OFF
    add x14, x14, x13, lsl #4
    ldp x15, x16, [x14]
    mov x17, x10
    add x8, x10, #1
    casal x17, x8, [x9]
    cmp x17, x10
    b.ne .Ldq_steal_fail
    stp x15, x16, [x1]
    mov x0, #1
    ret
.Ldq_steal_fail:
    mov x0, #0
    ret

// static void global_push(fn x0, arg x1)
.Lglobal_push:
    stp x29, x30, [sp, #-32]!
    mov x29, sp
    stp x19, x20, [sp, #16]
    mov x19, x0
    mov x20, x1

    adrp x0, _g_global_mu@PAGE
    add x0, x0, _g_global_mu@PAGEOFF
    bl _pthread_mutex_lock

    adrp x9, _g_global_len@PAGE
    ldr x10, [x9, _g_global_len@PAGEOFF]
    cmp x10, #RUSH_GLOBAL_CAP
    b.hs .Lgp_unlock            // should not overflow 16k queue in normal workloads

    adrp x11, _g_global_tail@PAGE
    ldr x12, [x11, _g_global_tail@PAGEOFF]
    adrp x13, _g_global_buf@PAGE
    ldr x13, [x13, _g_global_buf@PAGEOFF]
    add x14, x13, x12, lsl #4
    stp x19, x20, [x14]

    add x12, x12, #1
    and x12, x12, #RUSH_GLOBAL_MASK
    str x12, [x11, _g_global_tail@PAGEOFF]

    add x10, x10, #1
    str x10, [x9, _g_global_len@PAGEOFF]
    adrp x11, _g_global_approx@PAGE
    add x11, x11, _g_global_approx@PAGEOFF
    stlr x10, [x11]

    adrp x0, _g_wake_cv@PAGE
    add x0, x0, _g_wake_cv@PAGEOFF
    bl _pthread_cond_signal

.Lgp_unlock:
    adrp x0, _g_global_mu@PAGE
    add x0, x0, _g_global_mu@PAGEOFF
    bl _pthread_mutex_unlock

    ldp x19, x20, [sp, #16]
    ldp x29, x30, [sp], #32
    ret

// static bool global_pop(RushJob *x0_out)
.Lglobal_pop:
    adrp x9, _g_global_approx@PAGE
    add x9, x9, _g_global_approx@PAGEOFF
    ldar x10, [x9]
    cbnz x10, .Lgpop_lock
    mov x0, #0
    ret
.Lgpop_lock:
    stp x29, x30, [sp, #-32]!
    mov x29, sp
    stp x19, x20, [sp, #16]
    mov x19, x0

    adrp x0, _g_global_mu@PAGE
    add x0, x0, _g_global_mu@PAGEOFF
    bl _pthread_mutex_lock

    adrp x9, _g_global_len@PAGE
    ldr x10, [x9, _g_global_len@PAGEOFF]
    cbnz x10, .Lgpop_take
    adrp x0, _g_global_mu@PAGE
    add x0, x0, _g_global_mu@PAGEOFF
    bl _pthread_mutex_unlock
    mov x0, #0
    b .Lgpop_ret

.Lgpop_take:
    adrp x11, _g_global_head@PAGE
    ldr x12, [x11, _g_global_head@PAGEOFF]
    adrp x13, _g_global_buf@PAGE
    ldr x13, [x13, _g_global_buf@PAGEOFF]
    add x14, x13, x12, lsl #4
    ldp x15, x16, [x14]
    stp x15, x16, [x19]

    add x12, x12, #1
    and x12, x12, #RUSH_GLOBAL_MASK
    str x12, [x11, _g_global_head@PAGEOFF]

    sub x10, x10, #1
    str x10, [x9, _g_global_len@PAGEOFF]
    adrp x11, _g_global_approx@PAGE
    add x11, x11, _g_global_approx@PAGEOFF
    stlr x10, [x11]

    adrp x0, _g_global_mu@PAGE
    add x0, x0, _g_global_mu@PAGEOFF
    bl _pthread_mutex_unlock
    mov x0, #1
.Lgpop_ret:
    ldp x19, x20, [sp, #16]
    ldp x29, x30, [sp], #32
    ret

// static bool pool_any_work_hint(void)
.Lany_work_hint:
    adrp x9, _g_global_approx@PAGE
    add x9, x9, _g_global_approx@PAGEOFF
    ldar x10, [x9]
    cbnz x10, .Lawh_yes

    adrp x9, _g_num_workers@PAGE
    ldr w10, [x9, _g_num_workers@PAGEOFF]
    adrp x11, _g_deques_ptr@PAGE
    ldr x11, [x11, _g_deques_ptr@PAGEOFF]
    mov w12, #0
    movz x15, #(DQ_SIZE & 0xFFFF)
    movk x15, #(DQ_SIZE >> 16), lsl #16
.Lawh_loop:
    cmp w12, w10
    b.hs .Lawh_no
    ldar x13, [x11, #DQ_TOP_OFF]
    add x14, x11, #DQ_BOT_OFF
    ldar x14, [x14]
    cmp x14, x13
    b.gt .Lawh_yes
    add x11, x11, x15
    add w12, w12, #1
    b .Lawh_loop
.Lawh_yes:
    mov x0, #1
    ret
.Lawh_no:
    mov x0, #0
    ret

// static bool pool_fetch_job(int64_t self_id, RushJob *out)
.Lpool_fetch:
    stp x29, x30, [sp, #-64]!
    mov x29, sp
    stp x19, x20, [sp, #16]
    stp x21, x22, [sp, #32]
    stp x23, x24, [sp, #48]
    mov x19, x0                 // self_id (-1 or 0..nw-1)
    mov x20, x1                 // out_job

    cmp x19, #0
    b.lt .Lpf_global
    adrp x9, _g_deques_ptr@PAGE
    ldr x9, [x9, _g_deques_ptr@PAGEOFF]
    movz x10, #(DQ_SIZE & 0xFFFF)
    movk x10, #(DQ_SIZE >> 16), lsl #16
    madd x0, x19, x10, x9
    mov x1, x20
    bl _rush_deque_pop
    cbnz x0, .Lpf_yes

.Lpf_global:
    mov x0, x20
    bl .Lglobal_pop
    cbnz x0, .Lpf_yes

    adrp x9, _g_num_workers@PAGE
    ldr w21, [x9, _g_num_workers@PAGEOFF]
    add x22, x19, #1            // start = self_id + 1 (0 if self_id == -1)
    mov x23, #0                 // off
.Lpf_steal_loop:
    cmp x23, x21
    b.hs .Lpf_no
    add x10, x22, x23
    udiv x11, x10, x21
    msub x10, x11, x21, x10     // idx = (start + off) % nw
    cmp x10, x19
    b.eq .Lpf_steal_next
    adrp x11, _g_deques_ptr@PAGE
    ldr x11, [x11, _g_deques_ptr@PAGEOFF]
    movz x12, #(DQ_SIZE & 0xFFFF)
    movk x12, #(DQ_SIZE >> 16), lsl #16
    madd x0, x10, x12, x11
    mov x1, x20
    bl _rush_deque_steal
    cbnz x0, .Lpf_yes
.Lpf_steal_next:
    add x23, x23, #1
    b .Lpf_steal_loop
.Lpf_yes:
    mov x0, #1
    b .Lpf_ret
.Lpf_no:
    mov x0, #0
.Lpf_ret:
    ldp x23, x24, [sp, #48]
    ldp x21, x22, [sp, #32]
    ldp x19, x20, [sp, #16]
    ldp x29, x30, [sp], #64
    ret

// static void *worker_main(void *x0_id_plus_1)
.Lworker_main:
    stp x29, x30, [sp, #-64]!
    mov x29, sp
    stp x19, x20, [sp, #16]
    stp x21, x22, [sp, #32]
    mov x19, x0                 // (id + 1)
    sub x20, x19, #1            // self_id = 0..nw-1

    // Enable concurrent MAP_JIT execution on Apple Silicon worker thread
    mov w0, #1
    bl _pthread_jit_write_protect_np

    adrp x9, _g_worker_key@PAGE
    ldr x0, [x9, _g_worker_key@PAGEOFF]
    mov x1, x19
    bl _pthread_setspecific

.Lw_loop:
    adrp x9, _g_stop_flag@PAGE
    add x9, x9, _g_stop_flag@PAGEOFF
    ldar w10, [x9]
    cbnz w10, .Lw_exit

    mov x0, x20
    add x1, sp, #48             // 16B RushJob {fn, arg}
    bl .Lpool_fetch
    cbz x0, .Lw_spin
    ldp x9, x0, [sp, #48]
    blr x9
    b .Lw_loop

.Lw_spin:
    mov w21, #1024
.Lw_spin_loop:
    yield
    adrp x9, _g_stop_flag@PAGE
    add x9, x9, _g_stop_flag@PAGEOFF
    ldar w10, [x9]
    cbnz w10, .Lw_exit
    mov x0, x20
    add x1, sp, #48
    bl .Lpool_fetch
    cbz x0, .Lw_spin_next
    ldp x9, x0, [sp, #48]
    blr x9
    b .Lw_loop
.Lw_spin_next:
    subs w21, w21, #1
    b.gt .Lw_spin_loop

    // Dekker handshake before parking on wake_cv
    adrp x0, _g_global_mu@PAGE
    add x0, x0, _g_global_mu@PAGEOFF
    bl _pthread_mutex_lock

    adrp x9, _g_sleeping@PAGE
    add x9, x9, _g_sleeping@PAGEOFF
    mov w10, #1
    ldaddal w10, w11, [x9]
    dmb ish

.Lw_wait_loop:
    adrp x9, _g_stop_flag@PAGE
    add x9, x9, _g_stop_flag@PAGEOFF
    ldar w10, [x9]
    cbnz w10, .Lw_wait_done
    bl .Lany_work_hint
    cbnz x0, .Lw_wait_done

    adrp x0, _g_wake_cv@PAGE
    add x0, x0, _g_wake_cv@PAGEOFF
    adrp x1, _g_global_mu@PAGE
    add x1, x1, _g_global_mu@PAGEOFF
    bl _pthread_cond_wait
    b .Lw_wait_loop

.Lw_wait_done:
    adrp x9, _g_sleeping@PAGE
    add x9, x9, _g_sleeping@PAGEOFF
    mov w10, #-1
    ldaddal w10, w11, [x9]

    adrp x0, _g_global_mu@PAGE
    add x0, x0, _g_global_mu@PAGEOFF
    bl _pthread_mutex_unlock
    b .Lw_loop

.Lw_exit:
    mov x0, #0
    ldp x21, x22, [sp, #32]
    ldp x19, x20, [sp, #16]
    ldp x29, x30, [sp], #64
    ret

// static uint32_t detect_worker_count(void)
.Ldetect_workers:
    stp x29, x30, [sp, #-16]!
    mov x29, sp
    adrp x9, _g_cfg_threads@PAGE
    ldr w0, [x9, _g_cfg_threads@PAGEOFF]
    cbnz w0, .Ldw_clamp
    adrp x0, .Lstr_rush_threads@PAGE
    add x0, x0, .Lstr_rush_threads@PAGEOFF
    bl _getenv
    cbz x0, .Ldw_sysconf
    ldrb w9, [x0]
    cbz w9, .Ldw_sysconf
    mov x1, #0
    mov w2, #10
    bl _strtol
    cmp x0, #0
    b.gt .Ldw_clamp
.Ldw_sysconf:
    mov w0, #SYS_SC_NPROCESSORS_ONLN
    bl _sysconf
    cmp x0, #0
    b.gt .Ldw_clamp
    mov w0, #4
.Ldw_clamp:
    cmp w0, #2
    b.ge .Ldw_hi
    mov w0, #2
.Ldw_hi:
    cmp w0, #RUSH_MAX_WORKERS
    b.le .Ldw_ret
    mov w0, #RUSH_MAX_WORKERS
.Ldw_ret:
    ldp x29, x30, [sp], #16
    ret

// static void ensure_pool(void) using ARMv8.1 LSE casal spin-once
.Lensure_pool:
    adrp x9, _g_pool_state@PAGE
    add x9, x9, _g_pool_state@PAGEOFF
    ldar x10, [x9]
    cmp x10, #2
    b.ne .Lep_slow
    ret
.Lep_slow:
    stp x29, x30, [sp, #-48]!
    mov x29, sp
    stp x19, x20, [sp, #16]
    stp x21, x22, [sp, #32]
.Lep_retry:
    adrp x19, _g_pool_state@PAGE
    add x19, x19, _g_pool_state@PAGEOFF
    ldar x10, [x19]
    cmp x10, #2
    b.eq .Lep_done
    cmp x10, #1
    b.ne .Lep_try_claim
    yield
    b .Lep_retry
.Lep_try_claim:
    mov x11, #0
    mov x12, #1
    casal x11, x12, [x19]
    cbnz x11, .Lep_retry

    // We won initialization!
    adrp x0, _g_global_mu@PAGE
    add x0, x0, _g_global_mu@PAGEOFF
    mov x1, #0
    bl _pthread_mutex_init

    adrp x0, _g_wake_cv@PAGE
    add x0, x0, _g_wake_cv@PAGEOFF
    mov x1, #0
    bl _pthread_cond_init

    mov x0, #(RUSH_GLOBAL_CAP * 16)
    bl _malloc
    adrp x9, _g_global_buf@PAGE
    str x0, [x9, _g_global_buf@PAGEOFF]

    adrp x0, _g_worker_key@PAGE
    add x0, x0, _g_worker_key@PAGEOFF
    mov x1, #0
    bl _pthread_key_create

    bl .Ldetect_workers
    mov w20, w0                 // nw
    adrp x9, _g_num_workers@PAGE
    str w20, [x9, _g_num_workers@PAGEOFF]

    // Allocate nw * DQ_SIZE (64-byte aligned, rounded to multiple of 64)
    movz x10, #(DQ_SIZE & 0xFFFF)
    movk x10, #(DQ_SIZE >> 16), lsl #16
    mul x21, x20, x10
    add x21, x21, #63
    and x21, x21, #-64
    mov x0, #64
    mov x1, x21
    bl _aligned_alloc
    mov x22, x0
    adrp x9, _g_deques_ptr@PAGE
    str x22, [x9, _g_deques_ptr@PAGEOFF]
    mov x0, x22
    mov w1, #0
    mov x2, x21
    bl _memset

    mov w21, #0                 // i
.Lep_spawn:
    cmp w21, w20
    b.hs .Lep_atexit
    adrp x9, _g_worker_threads@PAGE
    add x9, x9, _g_worker_threads@PAGEOFF
    add x0, x9, x21, lsl #3
    mov x1, #0
    adrp x2, .Lworker_main@PAGE
    add x2, x2, .Lworker_main@PAGEOFF
    add x3, x21, #1             // pass id + 1
    bl _pthread_create
    add w21, w21, #1
    b .Lep_spawn

.Lep_atexit:
    adrp x0, _rush_pool_shutdown@PAGE
    add x0, x0, _rush_pool_shutdown@PAGEOFF
    bl _atexit

    mov x10, #2
    stlr x10, [x19]
.Lep_done:
    ldp x21, x22, [sp, #32]
    ldp x19, x20, [sp, #16]
    ldp x29, x30, [sp], #48
    ret

// void _rush_set_threads(uint32_t n)
.globl _rush_set_threads
_rush_set_threads:
    cmp w0, #1
    b.ge .Lst_hi
    mov w0, #1
.Lst_hi:
    cmp w0, #RUSH_MAX_WORKERS
    b.le .Lst_store
    mov w0, #RUSH_MAX_WORKERS
.Lst_store:
    adrp x9, _g_cfg_threads@PAGE
    add x9, x9, _g_cfg_threads@PAGEOFF
    stlr w0, [x9]
    ret

// uint32_t _rush_num_threads(void)
.globl _rush_num_threads
_rush_num_threads:
    b .Ldetect_workers

// void _rush_pool_shutdown(void)
.globl _rush_pool_shutdown
_rush_pool_shutdown:
    adrp x9, _g_pool_state@PAGE
    add x9, x9, _g_pool_state@PAGEOFF
    ldar x10, [x9]
    cmp x10, #2
    b.eq .Lps_do
    ret
.Lps_do:
    stp x29, x30, [sp, #-32]!
    mov x29, sp
    stp x19, x20, [sp, #16]

    adrp x9, _g_stop_flag@PAGE
    add x9, x9, _g_stop_flag@PAGEOFF
    mov w10, #1
    swpal w10, w11, [x9]
    cbnz w11, .Lps_ret          // already shut down

    adrp x0, _g_global_mu@PAGE
    add x0, x0, _g_global_mu@PAGEOFF
    bl _pthread_mutex_lock
    adrp x0, _g_wake_cv@PAGE
    add x0, x0, _g_wake_cv@PAGEOFF
    bl _pthread_cond_broadcast
    adrp x0, _g_global_mu@PAGE
    add x0, x0, _g_global_mu@PAGEOFF
    bl _pthread_mutex_unlock

    adrp x9, _g_num_workers@PAGE
    ldr w19, [x9, _g_num_workers@PAGEOFF]
    mov w20, #0
.Lps_join:
    cmp w20, w19
    b.hs .Lps_free
    adrp x9, _g_worker_threads@PAGE
    add x9, x9, _g_worker_threads@PAGEOFF
    ldr x0, [x9, x20, lsl #3]
    mov x1, #0
    bl _pthread_join
    add w20, w20, #1
    b .Lps_join

.Lps_free:
    adrp x9, _g_deques_ptr@PAGE
    ldr x0, [x9, _g_deques_ptr@PAGEOFF]
    bl _free
    adrp x9, _g_global_buf@PAGE
    ldr x0, [x9, _g_global_buf@PAGEOFF]
    bl _free
    adrp x0, _g_wake_cv@PAGE
    add x0, x0, _g_wake_cv@PAGEOFF
    bl _pthread_cond_destroy
    adrp x0, _g_global_mu@PAGE
    add x0, x0, _g_global_mu@PAGEOFF
    bl _pthread_mutex_destroy

    adrp x9, _g_pool_state@PAGE
    add x9, x9, _g_pool_state@PAGEOFF
    stlr xzr, [x9]
.Lps_ret:
    ldp x19, x20, [sp, #16]
    ldp x29, x30, [sp], #32
    ret

// void _rush_pool_submit(RushJobFn x0_fn, void *x1_arg)
.globl _rush_pool_submit
_rush_pool_submit:
    stp x29, x30, [sp, #-32]!
    mov x29, sp
    stp x19, x20, [sp, #16]
    mov x19, x0
    mov x20, x1

    bl .Lensure_pool

    adrp x9, _g_worker_key@PAGE
    ldr x0, [x9, _g_worker_key@PAGEOFF]
    bl _pthread_getspecific
    cbz x0, .Lsub_global
    sub x9, x0, #1              // wid
    adrp x10, _g_deques_ptr@PAGE
    ldr x10, [x10, _g_deques_ptr@PAGEOFF]
    movz x11, #(DQ_SIZE & 0xFFFF)
    movk x11, #(DQ_SIZE >> 16), lsl #16
    madd x0, x9, x11, x10
    mov x1, x19
    mov x2, x20
    bl _rush_deque_push
    cbz x0, .Lsub_global

    // Fast wakeup only if a worker is parked
    dmb ish
    adrp x9, _g_sleeping@PAGE
    add x9, x9, _g_sleeping@PAGEOFF
    ldar w10, [x9]
    cbz w10, .Lsub_ret

    adrp x0, _g_global_mu@PAGE
    add x0, x0, _g_global_mu@PAGEOFF
    bl _pthread_mutex_lock
    adrp x0, _g_wake_cv@PAGE
    add x0, x0, _g_wake_cv@PAGEOFF
    bl _pthread_cond_signal
    adrp x0, _g_global_mu@PAGE
    add x0, x0, _g_global_mu@PAGEOFF
    bl _pthread_mutex_unlock
    b .Lsub_ret

.Lsub_global:
    mov x0, x19
    mov x1, x20
    bl .Lglobal_push
.Lsub_ret:
    ldp x19, x20, [sp, #16]
    ldp x29, x30, [sp], #32
    ret

// bool _rush_pool_help_one(void)
.globl _rush_pool_help_one
_rush_pool_help_one:
    stp x29, x30, [sp, #-32]!
    mov x29, sp
    bl .Lensure_pool
    adrp x9, _g_worker_key@PAGE
    ldr x0, [x9, _g_worker_key@PAGEOFF]
    bl _pthread_getspecific
    sub x0, x0, #1              // 0 -> -1 (external), id+1 -> id
    cmp x0, #0
    b.lt .Lho_none              // External/main thread yields instead of trapping actor tasks
    add x1, sp, #16
    bl .Lpool_fetch
    cbz x0, .Lho_none
    ldp x9, x0, [sp, #16]
    blr x9
    mov x0, #1
    ldp x29, x30, [sp], #32
    ret
.Lho_none:
    mov x0, #0
    ldp x29, x30, [sp], #32
    ret

// ---------------- Structured Task Groups ----------------

// void _rush_group_init(RushTaskGroup *x0)
.globl _rush_group_init
_rush_group_init:
    str wzr, [x0, #GRP_CANCEL_OFF]
    str wzr, [x0, #GRP_ACTIVE_OFF]
    str xzr, [x0, #GRP_CLEANUP_HEAD_OFF]
    dmb ish
    ret

// void _rush_group_begin(RushTaskGroup *x0)
.globl _rush_group_begin
_rush_group_begin:
    add x9, x0, #GRP_ACTIVE_OFF
    mov w10, #1
    ldaddal w10, w11, [x9]
    ret

// void _rush_group_end(RushTaskGroup *x0)
.globl _rush_group_end
_rush_group_end:
    add x9, x0, #GRP_ACTIVE_OFF
    mov w10, #-1
    ldaddal w10, w11, [x9]
    ret

// void _rush_group_cancel(RushTaskGroup *x0)
.globl _rush_group_cancel
_rush_group_cancel:
    add x9, x0, #GRP_CANCEL_OFF
    mov w10, #1
    stlr w10, [x9]
    ret

// void _rush_group_drain(RushTaskGroup *x0)
.globl _rush_group_drain
_rush_group_drain:
    stp x29, x30, [sp, #-32]!
    mov x29, sp
    str x19, [sp, #16]
    mov x19, x0
.Lgd_loop:
    add x9, x19, #GRP_ACTIVE_OFF
    ldar w10, [x9]
    cbz w10, .Lgd_done
    bl _rush_pool_help_one
    cbnz x0, .Lgd_loop
    yield
    b .Lgd_loop
.Lgd_done:
    ldr x19, [sp, #16]
    ldp x29, x30, [sp], #32
    ret

// void _rush_group_free_tasks(RushTaskGroup *x0)
.globl _rush_group_free_tasks
_rush_group_free_tasks:
    stp x29, x30, [sp, #-32]!
    mov x29, sp
    str x19, [sp, #16]
    add x9, x0, #GRP_CLEANUP_HEAD_OFF
    ldar x19, [x9]
    stlr xzr, [x9]
.Lgft_loop:
    cbz x19, .Lgft_done
    ldr x0, [x19, #TASK_NEXT_OFF]
    str x0, [sp, #24]
    mov x0, x19
    bl _free
    ldr x19, [sp, #24]
    b .Lgft_loop
.Lgft_done:
    ldr x19, [sp, #16]
    ldp x29, x30, [sp], #32
    ret

// ---------------- Async JIT Task Spawn / Await / Combinators ----------------

// static void jit_task_worker(RushJitTask *x0)
.Ljit_task_worker:
    stp x29, x30, [sp, #-32]!
    mov x29, sp
    stp x19, x20, [sp, #16]
    mov x20, x0                 // task ptr
    ldr x19, [x20, #TASK_GROUP_OFF] // keep x19 = group!

    // Check task or group cancel
    add x9, x20, #TASK_CANCEL_OFF
    ldar w10, [x9]
    cbnz w10, .Ljtw_done
    add x9, x19, #GRP_CANCEL_OFF
    ldar w10, [x9]
    cbnz w10, .Ljtw_done

    ldr x9, [x20, #TASK_FN_OFF]
    ldr x0, [x20, #TASK_ARG0_OFF]
    ldr x1, [x20, #TASK_ARG1_OFF]
    ldr x2, [x20, #TASK_ARG2_OFF]
    ldr x3, [x20, #TASK_ARG3_OFF]
    blr x9
    str x0, [x20, #TASK_RESULT_OFF]

.Ljtw_done:
    add x9, x20, #TASK_DONE_OFF
    mov w10, #1
    stlr w10, [x9]

    mov x0, x19
    bl _rush_group_end

    ldp x19, x20, [sp, #16]
    ldp x29, x30, [sp], #32
    ret

// RushJitTask *_rush_jit_spawn(group x0, fn_ptr x1, a0 x2, a1 x3, a2 x4, a3 x5)
.globl _rush_jit_spawn
_rush_jit_spawn:
    stp x29, x30, [sp, #-64]!
    mov x29, sp
    stp x19, x20, [sp, #16]
    stp x21, x22, [sp, #32]
    stp x23, x24, [sp, #48]
    mov x19, x0                 // group
    mov x20, x1                 // fn_ptr
    mov x21, x2
    mov x22, x3
    mov x23, x4
    mov x24, x5

    mov x0, #64
    mov x1, #TASK_SIZE
    bl _aligned_alloc
    mov x9, x0                  // task ptr (aligned 64B, 128B)
    stp xzr, xzr, [x9, #0]
    stp x19, x20, [x9, #16]     // [16]=group, [24]=fn_ptr
    stp x21, x22, [x9, #32]     // arg0, arg1
    stp x23, x24, [x9, #48]     // arg2, arg3
    stp xzr, xzr, [x9, #64]

    // Lock-free LSE casal push onto group->cleanup_head
    add x10, x19, #GRP_CLEANUP_HEAD_OFF
.Ljs_cas:
    ldar x11, [x10]
    str x11, [x9, #TASK_NEXT_OFF]
    mov x12, x11
    casal x12, x9, [x10]
    cmp x12, x11
    b.ne .Ljs_cas

    mov x20, x9                 // save task ptr across calls
    mov x0, x19
    bl _rush_group_begin

    adrp x0, .Ljit_task_worker@PAGE
    add x0, x0, .Ljit_task_worker@PAGEOFF
    mov x1, x20
    bl _rush_pool_submit

    mov x0, x20
    ldp x23, x24, [sp, #48]
    ldp x21, x22, [sp, #32]
    ldp x19, x20, [sp, #16]
    ldp x29, x30, [sp], #64
    ret

// int64_t _rush_jit_await(RushJitTask *x0)
.globl _rush_jit_await
_rush_jit_await:
    stp x29, x30, [sp, #-32]!
    mov x29, sp
    str x19, [sp, #16]
    mov x19, x0
.Lja_loop:
    add x9, x19, #TASK_DONE_OFF
    ldar w10, [x9]
    cbnz w10, .Lja_done
    bl _rush_pool_help_one
    cbnz x0, .Lja_loop
    yield
    b .Lja_loop
.Lja_done:
    ldr x0, [x19, #TASK_RESULT_OFF]
    ldr x19, [sp, #16]
    ldp x29, x30, [sp], #32
    ret

// void _rush_task_all(RushJitTask **x0_tasks, size_t x1_count, int64_t *x2_out)
.globl _rush_task_all
_rush_task_all:
    stp x29, x30, [sp, #-48]!
    mov x29, sp
    stp x19, x20, [sp, #16]
    stp x21, x22, [sp, #32]
    mov x19, x0
    mov x20, x1
    mov x21, x2
    mov x22, #0
.Lta_loop:
    cmp x22, x20
    b.hs .Lta_done
    ldr x0, [x19, x22, lsl #3]
    bl _rush_jit_await
    cbz x21, 1f
    str x0, [x21, x22, lsl #3]
1:
    add x22, x22, #1
    b .Lta_loop
.Lta_done:
    ldp x21, x22, [sp, #32]
    ldp x19, x20, [sp, #16]
    ldp x29, x30, [sp], #48
    ret

// int64_t _rush_task_race(RushJitTask **x0_tasks, size_t x1_count)
.globl _rush_task_race
_rush_task_race:
    cbz x1, .Ltr_empty
    stp x29, x30, [sp, #-48]!
    mov x29, sp
    stp x19, x20, [sp, #16]
    stp x21, x22, [sp, #32]
    mov x19, x0
    mov x20, x1
.Ltr_poll:
    mov x9, #0
.Ltr_scan:
    cmp x9, x20
    b.hs .Ltr_help
    ldr x10, [x19, x9, lsl #3]
    add x11, x10, #TASK_DONE_OFF
    ldar w12, [x11]
    cbnz w12, .Ltr_won
    add x9, x9, #1
    b .Ltr_scan
.Ltr_help:
    bl _rush_pool_help_one
    cbnz x0, .Ltr_poll
    yield
    b .Ltr_poll
.Ltr_won:
    mov x21, x9                 // winner idx
    ldr x22, [x10, #TASK_RESULT_OFF]
    mov x9, #0
    mov w12, #1
.Ltr_cancel_sib:
    cmp x9, x20
    b.hs .Ltr_ret
    cmp x9, x21
    b.eq .Ltr_skip
    ldr x10, [x19, x9, lsl #3]
    add x11, x10, #TASK_CANCEL_OFF
    stlr w12, [x11]
.Ltr_skip:
    add x9, x9, #1
    b .Ltr_cancel_sib
.Ltr_ret:
    mov x0, x22
    ldp x21, x22, [sp, #32]
    ldp x19, x20, [sp, #16]
    ldp x29, x30, [sp], #48
    ret
.Ltr_empty:
    mov x0, #0
    ret

// ---------------- Lock-Free Bounded MPMC Channel (Vyukov LSE) ----------------

// RushChannel *_rush_chan_create(size_t x0_cap)
.globl _rush_chan_create
_rush_chan_create:
    stp x29, x30, [sp, #-32]!
    mov x29, sp
    stp x19, x20, [sp, #16]
    cmp x0, #2
    b.hs .Lcc_pow2_init
    mov x0, #2
.Lcc_pow2_init:
    mov x19, #2
.Lcc_pow2:
    cmp x19, x0
    b.hs .Lcc_pow2_ok
    cmp x19, #65536
    b.hs .Lcc_pow2_ok
    lsl x19, x19, #1
    b .Lcc_pow2
.Lcc_pow2_ok:
    mov x0, #64
    mov x1, #((CH_SIZE + 63) & -64)
    bl _aligned_alloc
    mov x20, x0
    mov x1, #0
    mov x2, #CH_SIZE
    bl _memset

    str x19, [x20, #CH_CAP_OFF]
    sub x9, x19, #1
    str x9, [x20, #CH_MASK_OFF]

    lsl x9, x19, #5             // cap * 32
    add x9, x9, #63
    and x9, x9, #-64
    mov x0, #64
    mov x1, x9
    bl _aligned_alloc
    str x0, [x20, #CH_SLOTS_OFF]

    // Initialize slot[i].seq = i
    mov x9, #0
.Lcc_init_slots:
    cmp x9, x19
    b.hs .Lcc_done
    add x10, x0, x9, lsl #5
    str x9, [x10, #CH_SLOT_SEQ_OFF]
    str xzr, [x10, #CH_SLOT_VAL_OFF]
    add x9, x9, #1
    b .Lcc_init_slots
.Lcc_done:
    dmb ish
    mov x0, x20
    ldp x19, x20, [sp, #16]
    ldp x29, x30, [sp], #32
    ret

// int64_t _rush_chan_send(RushChannel *x0, int64_t x1_val) -> 0=ok, -1=closed
.globl _rush_chan_send
_rush_chan_send:
    stp x29, x30, [sp, #-48]!
    mov x29, sp
    stp x19, x20, [sp, #16]
    str x21, [sp, #32]
    mov x19, x0                 // ch
    mov x20, x1                 // val
    mov w21, #0                 // backoff counter
.Lcs_loop:
    add x9, x19, #CH_CLOSED_OFF
    ldar w10, [x9]
    cbnz w10, .Lcs_closed

    add x9, x19, #CH_ENQ_OFF
    ldar x10, [x9]              // pos
    ldr x11, [x19, #CH_MASK_OFF]
    and x12, x10, x11
    ldr x13, [x19, #CH_SLOTS_OFF]
    add x13, x13, x12, lsl #5
    ldar x14, [x13, #CH_SLOT_SEQ_OFF]
    subs x15, x14, x10
    b.lt .Lcs_full
    b.gt .Lcs_contend

    mov x16, x10
    add x17, x10, #1
    casal x16, x17, [x9]
    cmp x16, x10
    b.ne .Lcs_loop_reset

    str x20, [x13, #CH_SLOT_VAL_OFF]
    stlr x17, [x13, #CH_SLOT_SEQ_OFF]
    mov x0, #0
    b .Lcs_ret

.Lcs_loop_reset:
    mov w21, #0
    b .Lcs_loop
.Lcs_full:
    yield
    add w21, w21, #1
    cmp w21, #64
    b.lo .Lcs_loop
    mov w21, #0
    bl _sched_yield
    b .Lcs_loop
.Lcs_contend:
    yield
    b .Lcs_loop
.Lcs_closed:
    mov x0, #-1
.Lcs_ret:
    ldr x21, [sp, #32]
    ldp x19, x20, [sp, #16]
    ldp x29, x30, [sp], #48
    ret

// int64_t _rush_chan_recv(RushChannel *x0, int64_t *x1_out, int64_t x2_block) -> 1=ok, 0=closed/empty
.globl _rush_chan_recv
_rush_chan_recv:
    stp x29, x30, [sp, #-48]!
    mov x29, sp
    stp x19, x20, [sp, #16]
    stp x21, x22, [sp, #32]
    mov x19, x0                 // ch
    mov x20, x1                 // out_val
    mov x21, x2                 // block
    mov w22, #0                 // backoff counter
.Lcr_loop:
    add x9, x19, #CH_DEQ_OFF
    ldar x10, [x9]              // pos
    ldr x11, [x19, #CH_MASK_OFF]
    and x12, x10, x11
    ldr x13, [x19, #CH_SLOTS_OFF]
    add x13, x13, x12, lsl #5
    ldar x14, [x13, #CH_SLOT_SEQ_OFF]
    add x15, x10, #1
    subs x16, x14, x15
    b.lt .Lcr_empty
    b.gt .Lcr_contend

    mov x17, x10
    add x8, x10, #1
    casal x17, x8, [x9]
    cmp x17, x10
    b.ne .Lcr_loop_reset

    ldr x14, [x13, #CH_SLOT_VAL_OFF]
    cbz x20, .Lcr_skip_store
    str x14, [x20]
.Lcr_skip_store:
    ldr x15, [x19, #CH_CAP_OFF]
    add x15, x10, x15
    stlr x15, [x13, #CH_SLOT_SEQ_OFF]
    mov x0, #1
    b .Lcr_ret

.Lcr_loop_reset:
    mov w22, #0
    b .Lcr_loop
.Lcr_empty:
    add x9, x19, #CH_CLOSED_OFF
    ldar w11, [x9]
    cbz w11, .Lcr_not_closed
    add x9, x19, #CH_ENQ_OFF
    ldar x12, [x9]
    cmp x12, x10
    b.ls .Lcr_none
    yield
    b .Lcr_loop
.Lcr_not_closed:
    cbz x21, .Lcr_none
    yield
    add w22, w22, #1
    cmp w22, #64
    b.lo .Lcr_loop
    mov w22, #0
    bl _sched_yield
    b .Lcr_loop
.Lcr_contend:
    yield
    b .Lcr_loop
.Lcr_none:
    mov x0, #0
.Lcr_ret:
    ldp x21, x22, [sp, #32]
    ldp x19, x20, [sp, #16]
    ldp x29, x30, [sp], #48
    ret

// void _rush_chan_close(RushChannel *x0)
.globl _rush_chan_close
_rush_chan_close:
    add x9, x0, #CH_CLOSED_OFF
    mov w10, #1
    stlr w10, [x9]
    ret

// void _rush_chan_free(RushChannel *x0)
.globl _rush_chan_free
_rush_chan_free:
    cbz x0, .Lcf_ret
    stp x29, x30, [sp, #-32]!
    mov x29, sp
    str x19, [sp, #16]
    mov x19, x0
    ldr x0, [x19, #CH_SLOTS_OFF]
    bl _free
    mov x0, x19
    bl _free
    ldr x19, [sp, #16]
    ldp x29, x30, [sp], #32
.Lcf_ret:
    ret

// ---------------- Multi-Core Parallel Range Dispatcher ----------------

// ParJob layout (64 bytes): [0]=chunk_fn, [8]=env_ptr, [16]=c_start, [24]=c_end, [32]=result, [40]=group, [48]=&done
.Lpar_range_worker:
    stp x29, x30, [sp, #-32]!
    mov x29, sp
    stp x19, x20, [sp, #16]
    mov x20, x0                 // job ptr
    ldr x19, [x20, #40]         // x19 = group (live in chunk_fn!)
    ldr x9, [x20, #0]           // chunk_fn
    ldr x0, [x20, #8]           // env_ptr
    ldr x1, [x20, #16]          // c_start
    ldr x2, [x20, #24]          // c_end
    blr x9
    str x0, [x20, #32]          // store partial result
    mov x0, x19
    bl _rush_group_end
    ldr x9, [x20, #48]
    mov w10, #1
    ldaddal w10, w11, [x9]
    ldp x19, x20, [sp, #16]
    ldp x29, x30, [sp], #32
    ret

// int64_t _rush_par_range_exec(group x0, chunk_fn x1, env x2, start x3, end x4, kind x5)
.globl _rush_par_range_exec
_rush_par_range_exec:
    subs x9, x4, x3
    b.gt .Lpre_nonempty
    mov x0, #0
    ret
.Lpre_nonempty:
    stp x29, x30, [sp, #-80]!
    mov x29, sp
    stp x19, x20, [sp, #16]
    stp x21, x22, [sp, #32]
    stp x23, x24, [sp, #48]
    stp x25, x26, [sp, #64]
    mov x19, x0                 // group
    mov x20, x1                 // chunk_fn
    mov x21, x2                 // env_ptr
    mov x22, x3                 // start
    mov x23, x4                 // end
    mov x24, x5                 // kind
    mov x25, x9                 // total = end - start

    cmp x25, #256
    b.lo .Lpre_inline
    bl .Ldetect_workers
    cmp w0, #1
    b.ls .Lpre_inline
    b .Lpre_parallel

.Lpre_inline:
    mov x0, x21
    mov x1, x22
    mov x2, x23
    blr x20
    cmp x24, #PAR_KIND_FOR
    b.ne .Lpre_ret
    mov x0, #0
    b .Lpre_ret

.Lpre_parallel:
    mov w26, w0                 // n_chunks = nw (one per core)
    cmp x26, x25
    b.ls .Lpre_cap64
    mov x26, x25
.Lpre_cap64:
    cmp x26, #64
    b.ls .Lpre_alloc_jobs
    mov x26, #64                // n_chunks in [2..64]

.Lpre_alloc_jobs:
    // Reserve 4096 bytes for 64 jobs + 16 bytes for _Atomic uint32_t done on stack
    sub sp, sp, #1, lsl #12
    sub sp, sp, #16
    str wzr, [sp, #4096]        // done = 0
    add x9, sp, #4096           // &done

    udiv x10, x25, x26          // base_sz = total / n_chunks
    msub x11, x10, x26, x25     // rem = total % n_chunks
    mov x12, x22                // cur = start
    mov x13, #0                 // c = 0
    mov x14, sp                 // job ptr
.Lpre_fill:
    cmp x13, x26
    b.hs .Lpre_wait
    add x15, x10, #0
    cmp x13, x11
    b.hs .Lpre_no_rem
    add x15, x15, #1
.Lpre_no_rem:
    add x16, x12, x15           // c_end
    stp x20, x21, [x14, #0]     // chunk_fn, env_ptr
    stp x12, x16, [x14, #16]    // c_start, c_end
    str xzr, [x14, #32]
    str x19, [x14, #40]         // group
    str x9, [x14, #48]          // &done
    mov x12, x16
    add x14, x14, #64
    add x13, x13, #1
    b .Lpre_fill

.Lpre_wait:
    // Batch-submit chunks 1..n_chunks-1 under a single global lock + broadcast,
    // then run chunk 0 inline on the caller thread!
    bl .Lensure_pool
    sub x25, x26, #1            // expected worker completions = n_chunks - 1
    add x9, x19, #GRP_ACTIVE_OFF
    ldaddal w25, w10, [x9]

    adrp x0, _g_global_mu@PAGE
    add x0, x0, _g_global_mu@PAGEOFF
    bl _pthread_mutex_lock

    adrp x9, _g_global_len@PAGE
    ldr x10, [x9, _g_global_len@PAGEOFF]
    add x11, x10, x25
    cmp x11, #RUSH_GLOBAL_CAP
    b.hi .Lpre_fallback_unlock

    adrp x11, _g_global_tail@PAGE
    ldr x12, [x11, _g_global_tail@PAGEOFF]
    adrp x13, _g_global_buf@PAGE
    ldr x13, [x13, _g_global_buf@PAGEOFF]
    adrp x14, .Lpar_range_worker@PAGE
    add x14, x14, .Lpar_range_worker@PAGEOFF
    mov x15, #1                 // c = 1..n_chunks-1
    mov x16, sp                 // jobs base
.Lpre_batch_loop:
    cmp x15, x26
    b.hs .Lpre_batch_done
    add x17, x16, x15, lsl #6   // &jobs[c]
    add x0, x13, x12, lsl #4
    stp x14, x17, [x0]
    add x12, x12, #1
    and x12, x12, #RUSH_GLOBAL_MASK
    add x15, x15, #1
    b .Lpre_batch_loop
.Lpre_batch_done:
    str x12, [x11, _g_global_tail@PAGEOFF]
    add x10, x10, x25
    str x10, [x9, _g_global_len@PAGEOFF]
    adrp x11, _g_global_approx@PAGE
    add x11, x11, _g_global_approx@PAGEOFF
    stlr x10, [x11]

    adrp x0, _g_wake_cv@PAGE
    add x0, x0, _g_wake_cv@PAGEOFF
    bl _pthread_cond_broadcast
    adrp x0, _g_global_mu@PAGE
    add x0, x0, _g_global_mu@PAGEOFF
    bl _pthread_mutex_unlock
    b .Lpre_run_chunk0

.Lpre_fallback_unlock:
    adrp x0, _g_global_mu@PAGE
    add x0, x0, _g_global_mu@PAGEOFF
    bl _pthread_mutex_unlock
    mov x22, #1
    mov x23, sp
.Lpre_fb_loop:
    cmp x22, x26
    b.hs .Lpre_run_chunk0
    adrp x0, .Lpar_range_worker@PAGE
    add x0, x0, .Lpar_range_worker@PAGEOFF
    add x1, x23, x22, lsl #6
    bl _rush_pool_submit
    add x22, x22, #1
    b .Lpre_fb_loop

.Lpre_run_chunk0:
    // Caller computes chunk 0 inline while workers start chunks 1..n_chunks-1
    ldr x0, [sp, #8]            // jobs[0].env_ptr
    ldr x1, [sp, #16]           // jobs[0].c_start
    ldr x2, [sp, #24]           // jobs[0].c_end
    blr x20
    str x0, [sp, #32]           // jobs[0].result

.Lpre_help_wait:
    add x9, sp, #4096
    ldar w10, [x9]
    cmp w10, w25
    b.hs .Lpre_reduce
    bl _rush_pool_help_one
    cbnz x0, .Lpre_help_wait
    yield
    b .Lpre_help_wait

.Lpre_reduce:
    cmp x24, #PAR_KIND_FOR
    b.eq .Lpre_zero
    cmp x24, #PAR_KIND_SUM_F64
    b.eq .Lpre_red_f64

    mov x0, #0
    mov x9, #0
    mov x10, sp
.Lpre_ri_loop:
    cmp x9, x26
    b.hs .Lpre_free_jobs
    ldr x11, [x10, #32]
    add x0, x0, x11
    add x10, x10, #64
    add x9, x9, #1
    b .Lpre_ri_loop

.Lpre_red_f64:
    movi d0, #0
    mov x9, #0
    mov x10, sp
.Lpre_rf_loop:
    cmp x9, x26
    b.hs .Lpre_rf_done
    ldr d1, [x10, #32]
    fadd d0, d0, d1
    add x10, x10, #64
    add x9, x9, #1
    b .Lpre_rf_loop
.Lpre_rf_done:
    fmov x0, d0
    b .Lpre_free_jobs

.Lpre_zero:
    mov x0, #0
.Lpre_free_jobs:
    add sp, sp, #16
    add sp, sp, #1, lsl #12
.Lpre_ret:
    ldp x25, x26, [sp, #64]
    ldp x23, x24, [sp, #48]
    ldp x21, x22, [sp, #32]
    ldp x19, x20, [sp, #16]
    ldp x29, x30, [sp], #80
    ret

.section __TEXT,__const
.Lstr_rush_threads:
    .asciz "RUSH_THREADS"


