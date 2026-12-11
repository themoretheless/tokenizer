// Rush Pure ARM64 ASM Test Suite (8/8 suites, 0 C files)

#include "defs.inc"

.section __TEXT,__cstring,cstring_literals
.align 2
.Ls_hdr:        .asciz "=== Rush Pure-ASM Test Suite (8/8) ===\n"
.Ls_pass:       .asciz "PASS\n"
.Ls_fail:       .asciz "FAIL\n"
.Ls_summary:    .asciz "=== Summary: "
.Ls_slash8:     .asciz "/8 passed ===\n"

.Ls_t1:         .asciz "[1/8] ISA & multi-core pool ............. "
.Ls_t2:         .asciz "[2/8] Hardware CRC32 & NEON SIMD ........ "
.Ls_t3:         .asciz "[3/8] LSE Chase-Lev 10k work-stealing ... "
.Ls_t4:         .asciz "[4/8] LSE Vyukov MPMC 4P/4C channel ..... "
.Ls_t5:         .asciz "[5/8] Sync JIT (FMA, loops, fib(20)) .... "
.Ls_t6:         .asciz "[6/8] Multi-core async/spawn/par_fib(26). "
.Ls_t7:         .asciz "[7/8] Multi-core par_sum/count/par_for .. "
.Ls_t8:         .asciz "[8/8] End-to-end spawn+chan script ...... "

// Test data strings
.Ls_crc_in:     .asciz "hello_rush"
.Ls_ws_in:      .asciz "   \t\nhello"
.Ls_id_in:      .asciz "foo_bar123+1"

// Test Rush scripts
.Ls_s5_arith:   .asciz "1 + 2 * 3 - 4"
.Ls_s5_fma:     .asciz "fn f(a, b, c) { return c + a * b }; f(2.0, 3.0, 5.0)"
.Ls_s5_while:   .asciz "let s = 0; let i = 0; while i < 10 { if i % 2 == 0 { s += i }; i += 1 }; s"
.Ls_s5_for:     .asciz "let s = 0; for i in range_iter(1, 11) { s += i }; s"
.Ls_s5_fib:     .asciz "fn fib(n) { if n <= 1 { return n }; return fib(n-1) + fib(n-2) }; fib(20)"

.Ls_s6_async:   .asciz "async fn sq(x) { return x * x }; await sq(12)"
.Ls_s6_pfib:    .asciz "fn par_fib(n) { if n <= 1 { return n }; if n <= 18 { return par_fib(n-1) + par_fib(n-2) }; let t = spawn par_fib(n-1); let b = par_fib(n-2); return await t + b }; par_fib(26)"
.Ls_s6_race:    .asciz "let t1 = spawn { 100 + 23 }; let t2 = spawn { 200 + 45 }; let r = task_race(t1, t2); await t1; await t2; r"

.Ls_s7_psum:    .asciz "range_iter(0, 100000) | map(x => x * 2 + 1) | filter(y => y % 3 != 0) | par_sum()"
.Ls_s7_ssum:    .asciz "range_iter(0, 100000) | map(x => x * 2 + 1) | filter(y => y % 3 != 0) | sum()"
.Ls_s7_pcnt:    .asciz "range_iter(0, 100000) | filter(x => x % 7 == 0) | par_count()"
.Ls_s7_scnt:    .asciz "range_iter(0, 100000) | filter(x => x % 7 == 0) | count()"
.Ls_s7_pfor:    .asciz "let ch = chan(256); par_for(0, 200, i => { send(ch, i) }); close(ch); let s = 0; let k = 0; while k < 200 { s += recv(ch); k += 1 }; s"

.Ls_s8_e2e:
    .asciz "let ch = chan(16)\nlet p1 = spawn { for i in range_iter(1, 501) { send(ch, i) }; 0 }\nlet p2 = spawn { for i in range_iter(1, 501) { send(ch, i) }; 0 }\nlet s = 0\nlet n = 0\nwhile n < 1000 { s += recv(ch); n += 1 }\nawait p1\nawait p2\nclose(ch)\nif num_threads() >= 2 { s } else { -1 }"
.Ls_s8_cons:
    .asciz "let ch = chan(8)\nlet p1 = spawn { for i in range_iter(1, 101) { send(ch, i) }; 0 }\nlet p2 = spawn { for i in range_iter(101, 201) { send(ch, i) }; 0 }\nlet cons = spawn { let s = 0; let v = recv(ch); while v > 0 { s += v; v = recv(ch) }; s }\nawait p1\nawait p2\nclose(ch)\nawait cons"

.section __TEXT,__const
.align 3
.Lv4_a:     .double 1.0, 2.0, 3.0, 4.0
.Lv4_b:     .double 5.0, 6.0, 7.0, 8.0
.Lv4_c:     .double 1.5, 2.5, 3.5, 4.5
.Lf16_arr:  .double 1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0, 10.0, 11.0, 12.0, 13.0, 14.0, 15.0, 16.0
.Lf_70:     .double 70.0
.Lf_11:     .double 11.0
.Lf_136:    .double 136.0
.Lf_11_5:   .double 11.5

.section __TEXT,__text,regular,pure_instructions
.align 2

// Helper: eval cstr x0 -> writes RushAsmResult to x1, returns w0 = 0 ok / -1 err
.Leval_cstr:
    stp x29, x30, [sp, #-32]!
    mov x29, sp
    stp x19, x20, [sp, #16]
    mov x19, x0
    mov x20, x1
    bl _strlen
    mov x1, x0
    mov x0, x19
    mov w2, #0
    mov x3, x20
    bl _rush_asm_eval
    ldp x19, x20, [sp, #16]
    ldp x29, x30, [sp], #32
    ret

// Work-stealing LSE increment job: x0 = uint64_t *counter
.Lws_inc_job:
    mov x9, #1
    ldaddal x9, x10, [x0]
    mov x0, #0
    ret

// MPMC producer job: x0 = RushChannel *ch -> sends 1..1000
.Lmp_prod_job:
    stp x29, x30, [sp, #-32]!
    mov x29, sp
    stp x19, x20, [sp, #16]
    mov x19, x0
    mov x20, #1
1:
    cmp x20, #1000
    b.gt 2f
    mov x0, x19
    mov x1, x20
    bl _rush_chan_send
    add x20, x20, #1
    b 1b
2:
    mov x0, #0
    ldp x19, x20, [sp, #16]
    ldp x29, x30, [sp], #32
    ret

// MPMC consumer job: x0 = RushChannel *ch -> returns sum of received values
.Lmp_cons_job:
    stp x29, x30, [sp, #-48]!
    mov x29, sp
    stp x19, x20, [sp, #16]
    mov x19, x0                 // ch
    mov x20, #0                 // sum
1:
    mov x0, x19
    add x1, sp, #32             // &val
    mov x2, #1                  // block=1
    bl _rush_chan_recv
    cbz x0, 2f
    ldr x1, [sp, #32]
    add x20, x20, x1
    b 1b
2:
    mov x0, x20
    ldp x19, x20, [sp, #16]
    ldp x29, x30, [sp], #48
    ret

// Print PASS or FAIL depending on w0 == 1, update passed count in x19
.Lreport_case:
    stp x29, x30, [sp, #-16]!
    mov x29, sp
    cbz w0, 1f
    add x19, x19, #1
    mov w0, #1
    adrp x1, .Ls_pass@PAGE
    add x1, x1, .Ls_pass@PAGEOFF
    bl _rush_write_cstr
    b 2f
1:
    mov w0, #1
    adrp x1, .Ls_fail@PAGE
    add x1, x1, .Ls_fail@PAGEOFF
    bl _rush_write_cstr
2:
    ldp x29, x30, [sp], #16
    ret

.globl _main
_main:
    stp x29, x30, [sp, #-64]!
    mov x29, sp
    stp x19, x20, [sp, #16]
    stp x21, x22, [sp, #32]
    str x23, [sp, #48]

    mov x19, #0                 // passed count

    // Header
    mov w0, #1
    adrp x1, .Ls_hdr@PAGE
    add x1, x1, .Ls_hdr@PAGEOFF
    bl _rush_write_cstr

    // =================================================================
    // [1/8] ISA Report & Multi-core Pool
    // =================================================================
    bl _rush_isa_report
    mov w0, #1
    adrp x1, .Ls_t1@PAGE
    add x1, x1, .Ls_t1@PAGEOFF
    bl _rush_write_cstr
    bl _rush_num_threads
    cmp w0, #2
    cset w0, hs
    bl .Lreport_case

    // =================================================================
    // [2/8] Hardware CRC32 & NEON SIMD
    // =================================================================
    mov w0, #1
    adrp x1, .Ls_t2@PAGE
    add x1, x1, .Ls_t2@PAGEOFF
    bl _rush_write_cstr

    mov w20, #1                 // ok flag
    adrp x0, .Ls_crc_in@PAGE
    add x0, x0, .Ls_crc_in@PAGEOFF
    mov x1, #10
    bl _rush_crc32_hash
    mov x21, x0
    cbz x21, .Lt2_fail
    adrp x0, .Ls_crc_in@PAGE
    add x0, x0, .Ls_crc_in@PAGEOFF
    mov x1, #10
    bl _rush_crc32_hash
    cmp x0, x21
    b.ne .Lt2_fail

    adrp x0, .Ls_ws_in@PAGE
    add x0, x0, .Ls_ws_in@PAGEOFF
    mov x1, #10
    mov x2, #0
    bl _rush_simd_skip_ws
    cmp x0, #5
    b.ne .Lt2_fail

    adrp x0, .Ls_id_in@PAGE
    add x0, x0, .Ls_id_in@PAGEOFF
    mov x1, #12
    mov x2, #0
    bl _rush_simd_scan_ident
    cmp x0, #10
    b.ne .Lt2_fail

    adrp x0, .Lv4_a@PAGE
    add x0, x0, .Lv4_a@PAGEOFF
    adrp x1, .Lv4_b@PAGE
    add x1, x1, .Lv4_b@PAGEOFF
    bl _rush_simd_vec4_dot
    adrp x0, .Lf_70@PAGE
    add x0, x0, .Lf_70@PAGEOFF
    ldr d1, [x0]
    fcmp d0, d1
    b.ne .Lt2_fail

    // vec4_fma: out[1] = 2.5 + 2.0 * 6.0 = 14.5, out[0] = 1.5 + 1.0*5.0 = 6.5
    sub sp, sp, #32
    mov x0, sp
    adrp x1, .Lv4_a@PAGE
    add x1, x1, .Lv4_a@PAGEOFF
    adrp x2, .Lv4_b@PAGE
    add x2, x2, .Lv4_b@PAGEOFF
    adrp x3, .Lv4_c@PAGE
    add x3, x3, .Lv4_c@PAGEOFF
    bl _rush_simd_vec4_fma
    ldr d0, [sp, #0]
    ldr d1, [sp, #8]
    fadd d0, d0, d1             // 6.5 + 14.5 = 21.0
    add sp, sp, #32
    fmov d2, #11.0
    // check d0 == 21.0: actually verify out[1] - out[0] == 8.0 or vec4_sum
    fmov x0, d0
    // double 21.0 = 0x4035000000000000
    movz x1, #0x4035, lsl #48
    cmp x0, x1
    b.ne .Lt2_fail

    adrp x0, .Lf16_arr@PAGE
    add x0, x0, .Lf16_arr@PAGEOFF
    mov x1, #16
    bl _rush_simd_f64_sum
    adrp x0, .Lf_136@PAGE
    add x0, x0, .Lf_136@PAGEOFF
    ldr d1, [x0]
    fcmp d0, d1
    b.eq .Lt2_rep
.Lt2_fail:
    mov w20, #0
.Lt2_rep:
    mov w0, w20
    bl .Lreport_case

    // =================================================================
    // [3/8] LSE Chase-Lev 10k work-stealing pool
    // =================================================================
    mov w0, #1
    adrp x1, .Ls_t3@PAGE
    add x1, x1, .Ls_t3@PAGEOFF
    bl _rush_write_cstr

    sub sp, sp, #96             // [0..63]=group, [64]=counter
    str xzr, [sp, #64]
    mov x0, sp
    bl _rush_group_init

    mov x20, #0                 // i = 0..9999
    adrp x21, .Lws_inc_job@PAGE
    add x21, x21, .Lws_inc_job@PAGEOFF
    add x22, sp, #64
1:
    movz x1, #10000
    cmp x20, x1
    b.hs 2f
    mov x0, sp
    mov x1, x21
    mov x2, x22
    mov x3, #0
    mov x4, #0
    mov x5, #0
    bl _rush_jit_spawn
    add x20, x20, #1
    b 1b
2:
    mov x0, sp
    bl _rush_group_drain
    mov x0, sp
    bl _rush_group_free_tasks
    ldr x0, [sp, #64]
    add sp, sp, #96
    movz x1, #10000
    cmp x0, x1
    cset w0, eq
    bl .Lreport_case

    // =================================================================
    // [4/8] LSE Vyukov MPMC 4P/4C channel
    // =================================================================
    mov w0, #1
    adrp x1, .Ls_t4@PAGE
    add x1, x1, .Ls_t4@PAGEOFF
    bl _rush_write_cstr

    mov x0, #64
    bl _rush_chan_create
    mov x20, x0                 // ch

    // Assert empty try_recv == 0
    sub sp, sp, #176            // [0..63]=grp, [64..95]=prods(4*8), [96..127]=cons(4*8), [128..159]=sums(4*8), [160]=tmp
    mov x0, x20
    add x1, sp, #160
    mov x2, #0
    bl _rush_chan_recv
    mov w21, w0                 // should be 0

    mov x0, sp
    bl _rush_group_init

    // Spawn 4 consumers first
    mov x22, #0
    adrp x23, .Lmp_cons_job@PAGE
    add x23, x23, .Lmp_cons_job@PAGEOFF
1:
    cmp x22, #4
    b.hs 2f
    mov x0, sp
    mov x1, x23
    mov x2, x20
    mov x3, #0
    mov x4, #0
    mov x5, #0
    bl _rush_jit_spawn
    add x1, sp, #96
    str x0, [x1, x22, lsl #3]
    add x22, x22, #1
    b 1b
2:
    // Spawn 4 producers
    mov x22, #0
    adrp x23, .Lmp_prod_job@PAGE
    add x23, x23, .Lmp_prod_job@PAGEOFF
3:
    cmp x22, #4
    b.hs 4f
    mov x0, sp
    mov x1, x23
    mov x2, x20
    mov x3, #0
    mov x4, #0
    mov x5, #0
    bl _rush_jit_spawn
    add x1, sp, #64
    str x0, [x1, x22, lsl #3]
    add x22, x22, #1
    b 3b
4:
    // Wait producers
    add x0, sp, #64
    mov x1, #4
    mov x2, #0
    bl _rush_task_all

    // Close channel so consumers drain and exit
    mov x0, x20
    bl _rush_chan_close

    // Wait consumers and collect sums
    add x0, sp, #96
    mov x1, #4
    add x2, sp, #128
    bl _rush_task_all

    // Check total sum == 4 * 500500 = 2002000
    ldr x0, [sp, #128]
    ldr x1, [sp, #136]
    add x0, x0, x1
    ldr x1, [sp, #144]
    add x0, x0, x1
    ldr x1, [sp, #152]
    add x22, x0, x1

    // Assert post-close try_recv == 0
    mov x0, x20
    add x1, sp, #160
    mov x2, #0
    bl _rush_chan_recv
    orr w21, w21, w0            // must still be 0

    mov x0, sp
    bl _rush_group_free_tasks
    mov x0, x20
    bl _rush_chan_free
    add sp, sp, #176

    mov w0, #0
    cbnz w21, .Lt4_rep
    // 2002000 = 0x1E8C50
    movz x1, #0x1E, lsl #16
    movk x1, #0x8C50
    cmp x22, x1
    cset w0, eq
.Lt4_rep:
    bl .Lreport_case

    // =================================================================
    // [5/8] Sync JIT (arithmetic, FMA, if/else, while, for, fib(20))
    // =================================================================
    mov w0, #1
    adrp x1, .Ls_t5@PAGE
    add x1, x1, .Ls_t5@PAGEOFF
    bl _rush_write_cstr

    sub sp, sp, #RES_SIZE
    mov w20, #1

    adrp x0, .Ls_s5_arith@PAGE
    add x0, x0, .Ls_s5_arith@PAGEOFF
    mov x1, sp
    bl .Leval_cstr
    cbnz w0, .Lt5_fail
    ldr x0, [sp, #RES_VAL_OFF]
    cmp x0, #3
    b.ne .Lt5_fail

    adrp x0, .Ls_s5_fma@PAGE
    add x0, x0, .Ls_s5_fma@PAGEOFF
    mov x1, sp
    bl .Leval_cstr
    cbnz w0, .Lt5_fail
    ldr d0, [sp, #RES_VAL_OFF]
    adrp x0, .Lf_11@PAGE
    add x0, x0, .Lf_11@PAGEOFF
    ldr d1, [x0]
    fcmp d0, d1
    b.ne .Lt5_fail

    adrp x0, .Ls_s5_while@PAGE
    add x0, x0, .Ls_s5_while@PAGEOFF
    mov x1, sp
    bl .Leval_cstr
    cbnz w0, .Lt5_fail
    ldr x0, [sp, #RES_VAL_OFF]
    cmp x0, #20
    b.ne .Lt5_fail

    adrp x0, .Ls_s5_for@PAGE
    add x0, x0, .Ls_s5_for@PAGEOFF
    mov x1, sp
    bl .Leval_cstr
    cbnz w0, .Lt5_fail
    ldr x0, [sp, #RES_VAL_OFF]
    cmp x0, #55
    b.ne .Lt5_fail

    adrp x0, .Ls_s5_fib@PAGE
    add x0, x0, .Ls_s5_fib@PAGEOFF
    mov x1, sp
    bl .Leval_cstr
    cbnz w0, .Lt5_fail
    ldr x0, [sp, #RES_VAL_OFF]
    movz x1, #6765
    cmp x0, x1
    b.eq .Lt5_done
.Lt5_fail:
    mov w20, #0
.Lt5_done:
    add sp, sp, #RES_SIZE
    mov w0, w20
    bl .Lreport_case

    // =================================================================
    // [6/8] Multi-core async / spawn / await / par_fib(26) / task_race
    // =================================================================
    mov w0, #1
    adrp x1, .Ls_t6@PAGE
    add x1, x1, .Ls_t6@PAGEOFF
    bl _rush_write_cstr

    sub sp, sp, #RES_SIZE
    mov w20, #1

    adrp x0, .Ls_s6_async@PAGE
    add x0, x0, .Ls_s6_async@PAGEOFF
    mov x1, sp
    bl .Leval_cstr
    cbnz w0, .Lt6_fail
    ldr x0, [sp, #RES_VAL_OFF]
    cmp x0, #144
    b.ne .Lt6_fail

    adrp x0, .Ls_s6_pfib@PAGE
    add x0, x0, .Ls_s6_pfib@PAGEOFF
    mov x1, sp
    bl .Leval_cstr
    cbnz w0, .Lt6_fail
    ldr x0, [sp, #RES_VAL_OFF]
    // 121393 = 0x1DA31
    movz x1, #0x1, lsl #16
    movk x1, #0xDA31
    cmp x0, x1
    b.ne .Lt6_fail

    adrp x0, .Ls_s6_race@PAGE
    add x0, x0, .Ls_s6_race@PAGEOFF
    mov x1, sp
    bl .Leval_cstr
    cbnz w0, .Lt6_fail
    ldr x0, [sp, #RES_VAL_OFF]
    cmp x0, #123
    b.eq .Lt6_done
    cmp x0, #245
    b.eq .Lt6_done
.Lt6_fail:
    mov w20, #0
.Lt6_done:
    add sp, sp, #RES_SIZE
    mov w0, w20
    bl .Lreport_case

    // =================================================================
    // [7/8] Multi-core par_sum / par_count / par_for parity
    // =================================================================
    mov w0, #1
    adrp x1, .Ls_t7@PAGE
    add x1, x1, .Ls_t7@PAGEOFF
    bl _rush_write_cstr

    sub sp, sp, #RES_SIZE
    mov w20, #1

    adrp x0, .Ls_s7_ssum@PAGE
    add x0, x0, .Ls_s7_ssum@PAGEOFF
    mov x1, sp
    bl .Leval_cstr
    cbnz w0, .Lt7_fail
    ldr x21, [sp, #RES_VAL_OFF]

    adrp x0, .Ls_s7_psum@PAGE
    add x0, x0, .Ls_s7_psum@PAGEOFF
    mov x1, sp
    bl .Leval_cstr
    cbnz w0, .Lt7_fail
    ldr x0, [sp, #RES_VAL_OFF]
    cmp x0, x21
    b.ne .Lt7_fail

    adrp x0, .Ls_s7_scnt@PAGE
    add x0, x0, .Ls_s7_scnt@PAGEOFF
    mov x1, sp
    bl .Leval_cstr
    cbnz w0, .Lt7_fail
    ldr x21, [sp, #RES_VAL_OFF]

    adrp x0, .Ls_s7_pcnt@PAGE
    add x0, x0, .Ls_s7_pcnt@PAGEOFF
    mov x1, sp
    bl .Leval_cstr
    cbnz w0, .Lt7_fail
    ldr x0, [sp, #RES_VAL_OFF]
    cmp x0, x21
    b.ne .Lt7_fail

    adrp x0, .Ls_s7_pfor@PAGE
    add x0, x0, .Ls_s7_pfor@PAGEOFF
    mov x1, sp
    bl .Leval_cstr
    cbnz w0, .Lt7_fail
    ldr x0, [sp, #RES_VAL_OFF]
    movz x1, #19900
    cmp x0, x1
    b.eq .Lt7_done
.Lt7_fail:
    mov w20, #0
.Lt7_done:
    add sp, sp, #RES_SIZE
    mov w0, w20
    bl .Lreport_case

    // =================================================================
    // [8/8] End-to-end spawn + chan Rush script
    // =================================================================
    mov w0, #1
    adrp x1, .Ls_t8@PAGE
    add x1, x1, .Ls_t8@PAGEOFF
    bl _rush_write_cstr

    sub sp, sp, #RES_SIZE
    adrp x0, .Ls_s8_e2e@PAGE
    add x0, x0, .Ls_s8_e2e@PAGEOFF
    mov x1, sp
    bl .Leval_cstr
    mov w20, w0
    ldr x21, [sp, #RES_VAL_OFF]
    add sp, sp, #RES_SIZE

    mov w0, #0
    cbnz w20, 2f
    // 2 * (500 * 501 / 2) = 250500 = 0x3D284
    movz x1, #0x3, lsl #16
    movk x1, #0xD284
    cmp x21, x1
    b.ne 2f

    // Also test spawned consumer drained via await p1; await p2; close(ch); await cons
    sub sp, sp, #RES_SIZE
    adrp x0, .Ls_s8_cons@PAGE
    add x0, x0, .Ls_s8_cons@PAGEOFF
    mov x1, sp
    bl .Leval_cstr
    mov w20, w0
    ldr x21, [sp, #RES_VAL_OFF]
    add sp, sp, #RES_SIZE
    mov w0, #0
    cbnz w20, 2f
    // 200 * 201 / 2 = 20100 = 0x4E84
    movz x1, #0x4E84
    cmp x21, x1
    cset w0, eq
2:
    bl .Lreport_case

    // Summary & exit code
    mov w0, #1
    adrp x1, .Ls_summary@PAGE
    add x1, x1, .Ls_summary@PAGEOFF
    bl _rush_write_cstr
    mov w0, #1
    mov x1, x19
    bl _rush_write_u64
    mov w0, #1
    adrp x1, .Ls_slash8@PAGE
    add x1, x1, .Ls_slash8@PAGEOFF
    bl _rush_write_cstr

    bl _rush_pool_shutdown
    cmp x19, #8
    cset w0, ne                 // 0 if 8/8, 1 otherwise

    ldr x23, [sp, #48]
    ldp x21, x22, [sp, #32]
    ldp x19, x20, [sp, #16]
    ldp x29, x30, [sp], #64
    ret
