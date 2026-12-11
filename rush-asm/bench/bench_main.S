// Rush Pure ARM64 ASM Benchmark Suite (0 C files)

#include "defs.inc"

.section __TEXT,__cstring,cstring_literals
.align 2
.Ls_hdr:        .asciz "\n=== Rush Pure-ASM Benchmark Suite (Apple M4 Max, 100% ARM64 .S) ===\n"
.Ls_b1_hdr:     .asciz "1. par_pipeline_sum (1,000,000 items)\n"
.Ls_b2_hdr:     .asciz "2. par_fib_forkjoin (fib(34) == 5702887)\n"
.Ls_b3_hdr:     .asciz "3. mpmc_channel_100k (4P/4C, 100,000 msgs)\n"
.Ls_b4_hdr:     .asciz "4. neon_vec4_dot_1m (1,000,000 vec4 dots)\n"
.Ls_b5_hdr:     .asciz "5. asm_jit_compile (1,000 JIT builds)\n"

.Ls_seq:        .asciz "   seq (1T ASM-JIT):     "
.Ls_par:        .asciz "   par (multi-core):     "
.Ls_mpmc:       .asciz "   throughput:           "
.Ls_dot:        .asciz "   latency:              "
.Ls_jit:        .asciz "   compile:              "
.Ls_ms:         .asciz " ms"
.Ls_res:        .asciz " (result="
.Ls_rparen_nl:  .asciz ")\n"
.Ls_speedup:    .asciz "   speedup:              "
.Ls_x_nl:       .asciz "x\n"
.Ls_m_per_s:    .asciz " M msgs/sec, "
.Ls_ns_msg:     .asciz " ns/msg\n"
.Ls_ns_dot:     .asciz " ns/dot\n"
.Ls_us_cmp:     .asciz " us/compile, "
.Ls_bytes_nl:   .asciz " bytes\n"
.Ls_nl:         .asciz "\n"
.Ls_parity_err: .asciz "   ERROR: parity mismatch!\n"

// Scripts
.Ls_b1_seq:
    .asciz "range_iter(0, 1000000) | map(x => x * 2 + 1) | filter(y => y % 3 != 0) | sum()"
.Ls_b1_par:
    .asciz "range_iter(0, 1000000) | map(x => x * 2 + 1) | filter(y => y % 3 != 0) | par_sum()"

.Ls_b2_seq:
    .asciz "fn fib(n) { if n <= 1 { return n }; return fib(n-1) + fib(n-2) }; fib(34)"
.Ls_b2_par:
    .asciz "fn par_fib(n) { if n <= 20 { if n <= 1 { return n }; return par_fib(n-1) + par_fib(n-2) }; let t = spawn par_fib(n-1); let b = par_fib(n-2); return await t + b }; par_fib(34)"

.Ls_b5_fma:
    .asciz "fn f(a, b, c) { return c + a * b }; f(2.0, 3.0, 5.0)"

.section __TEXT,__const
.align 3
.Lv4_a:     .double 1.1, 2.2, 3.3, 4.4
.Lv4_b:     .double 5.5, 6.6, 7.7, 8.8
.Lf_1e6:    .double 1000000.0
.Lf_1e3:    .double 1000.0
.Lf_1e5:    .double 100000.0

.section __TEXT,__text,regular,pure_instructions
.align 2

// Helper: eval cstr x0 -> writes RushAsmResult to x1, returns w0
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

// Print elapsed ns (x0) in ms (x0 / 1e6)
.Lprint_ms:
    stp x29, x30, [sp, #-16]!
    mov x29, sp
    ucvtf d0, x0
    adrp x9, .Lf_1e6@PAGE
    add x9, x9, .Lf_1e6@PAGEOFF
    ldr d1, [x9]
    fdiv d0, d0, d1
    mov w0, #1
    bl _rush_write_f64
    mov w0, #1
    adrp x1, .Ls_ms@PAGE
    add x1, x1, .Ls_ms@PAGEOFF
    bl _rush_write_cstr
    ldp x29, x30, [sp], #16
    ret

// MPMC 100k producer: x0 = ch -> sends 1..25000
.Lb_mp_prod:
    stp x29, x30, [sp, #-32]!
    mov x29, sp
    stp x19, x20, [sp, #16]
    mov x19, x0
    mov x20, #1
    movz x2, #25000
1:
    cmp x20, x2
    b.gt 2f
    mov x0, x19
    mov x1, x20
    stp x2, xzr, [sp, #-16]!
    bl _rush_chan_send
    ldp x2, xzr, [sp], #16
    add x20, x20, #1
    b 1b
2:
    mov x0, #0
    ldp x19, x20, [sp, #16]
    ldp x29, x30, [sp], #32
    ret

// MPMC 100k consumer: x0 = ch -> returns local sum
.Lb_mp_cons:
    stp x29, x30, [sp, #-48]!
    mov x29, sp
    stp x19, x20, [sp, #16]
    mov x19, x0
    mov x20, #0
1:
    mov x0, x19
    add x1, sp, #32
    mov x2, #1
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

.globl _main
_main:
    stp x29, x30, [sp, #-80]!
    mov x29, sp
    stp x19, x20, [sp, #16]
    stp x21, x22, [sp, #32]
    stp x23, x24, [sp, #48]
    stp x25, x26, [sp, #64]

    bl _rush_isa_report
    mov w0, #1
    adrp x1, .Ls_hdr@PAGE
    add x1, x1, .Ls_hdr@PAGEOFF
    bl _rush_write_cstr

    // =================================================================
    // 1. par_pipeline_sum (1,000,000 items)
    // =================================================================
    mov w0, #1
    adrp x1, .Ls_b1_hdr@PAGE
    add x1, x1, .Ls_b1_hdr@PAGEOFF
    bl _rush_write_cstr

    sub sp, sp, #RES_SIZE
    // Warmup
    adrp x0, .Ls_b1_par@PAGE
    add x0, x0, .Ls_b1_par@PAGEOFF
    mov x1, sp
    bl .Leval_cstr

    bl _rush_now_ns
    mov x19, x0
    adrp x0, .Ls_b1_seq@PAGE
    add x0, x0, .Ls_b1_seq@PAGEOFF
    mov x1, sp
    bl .Leval_cstr
    bl _rush_now_ns
    sub x20, x0, x19            // seq_ns
    ldr x21, [sp, #RES_VAL_OFF]

    bl _rush_now_ns
    mov x19, x0
    adrp x0, .Ls_b1_par@PAGE
    add x0, x0, .Ls_b1_par@PAGEOFF
    mov x1, sp
    bl .Leval_cstr
    bl _rush_now_ns
    sub x22, x0, x19            // par_ns
    ldr x23, [sp, #RES_VAL_OFF]
    add sp, sp, #RES_SIZE

    mov w0, #1
    adrp x1, .Ls_seq@PAGE
    add x1, x1, .Ls_seq@PAGEOFF
    bl _rush_write_cstr
    mov x0, x20
    bl .Lprint_ms
    mov w0, #1
    adrp x1, .Ls_res@PAGE
    add x1, x1, .Ls_res@PAGEOFF
    bl _rush_write_cstr
    mov w0, #1
    mov x1, x21
    bl _rush_write_i64
    mov w0, #1
    adrp x1, .Ls_rparen_nl@PAGE
    add x1, x1, .Ls_rparen_nl@PAGEOFF
    bl _rush_write_cstr

    mov w0, #1
    adrp x1, .Ls_par@PAGE
    add x1, x1, .Ls_par@PAGEOFF
    bl _rush_write_cstr
    mov x0, x22
    bl .Lprint_ms
    mov w0, #1
    adrp x1, .Ls_res@PAGE
    add x1, x1, .Ls_res@PAGEOFF
    bl _rush_write_cstr
    mov w0, #1
    mov x1, x23
    bl _rush_write_i64
    mov w0, #1
    adrp x1, .Ls_rparen_nl@PAGE
    add x1, x1, .Ls_rparen_nl@PAGEOFF
    bl _rush_write_cstr

    cmp x21, x23
    b.eq 1f
    mov w0, #1
    adrp x1, .Ls_parity_err@PAGE
    add x1, x1, .Ls_parity_err@PAGEOFF
    bl _rush_write_cstr
1:
    mov w0, #1
    adrp x1, .Ls_speedup@PAGE
    add x1, x1, .Ls_speedup@PAGEOFF
    bl _rush_write_cstr
    ucvtf d0, x20
    ucvtf d1, x22
    fdiv d0, d0, d1
    mov w0, #1
    bl _rush_write_f64
    mov w0, #1
    adrp x1, .Ls_x_nl@PAGE
    add x1, x1, .Ls_x_nl@PAGEOFF
    bl _rush_write_cstr

    // =================================================================
    // 2. par_fib_forkjoin (fib(34) == 5702887)
    // =================================================================
    mov w0, #1
    adrp x1, .Ls_b2_hdr@PAGE
    add x1, x1, .Ls_b2_hdr@PAGEOFF
    bl _rush_write_cstr

    sub sp, sp, #RES_SIZE
    bl _rush_now_ns
    mov x19, x0
    adrp x0, .Ls_b2_seq@PAGE
    add x0, x0, .Ls_b2_seq@PAGEOFF
    mov x1, sp
    bl .Leval_cstr
    bl _rush_now_ns
    sub x20, x0, x19            // seq_ns
    ldr x21, [sp, #RES_VAL_OFF]

    bl _rush_now_ns
    mov x19, x0
    adrp x0, .Ls_b2_par@PAGE
    add x0, x0, .Ls_b2_par@PAGEOFF
    mov x1, sp
    bl .Leval_cstr
    bl _rush_now_ns
    sub x22, x0, x19            // par_ns
    ldr x23, [sp, #RES_VAL_OFF]
    add sp, sp, #RES_SIZE

    mov w0, #1
    adrp x1, .Ls_seq@PAGE
    add x1, x1, .Ls_seq@PAGEOFF
    bl _rush_write_cstr
    mov x0, x20
    bl .Lprint_ms
    mov w0, #1
    adrp x1, .Ls_res@PAGE
    add x1, x1, .Ls_res@PAGEOFF
    bl _rush_write_cstr
    mov w0, #1
    mov x1, x21
    bl _rush_write_i64
    mov w0, #1
    adrp x1, .Ls_rparen_nl@PAGE
    add x1, x1, .Ls_rparen_nl@PAGEOFF
    bl _rush_write_cstr

    mov w0, #1
    adrp x1, .Ls_par@PAGE
    add x1, x1, .Ls_par@PAGEOFF
    bl _rush_write_cstr
    mov x0, x22
    bl .Lprint_ms
    mov w0, #1
    adrp x1, .Ls_res@PAGE
    add x1, x1, .Ls_res@PAGEOFF
    bl _rush_write_cstr
    mov w0, #1
    mov x1, x23
    bl _rush_write_i64
    mov w0, #1
    adrp x1, .Ls_rparen_nl@PAGE
    add x1, x1, .Ls_rparen_nl@PAGEOFF
    bl _rush_write_cstr

    cmp x21, x23
    b.eq 2f
    mov w0, #1
    adrp x1, .Ls_parity_err@PAGE
    add x1, x1, .Ls_parity_err@PAGEOFF
    bl _rush_write_cstr
2:
    mov w0, #1
    adrp x1, .Ls_speedup@PAGE
    add x1, x1, .Ls_speedup@PAGEOFF
    bl _rush_write_cstr
    ucvtf d0, x20
    ucvtf d1, x22
    fdiv d0, d0, d1
    mov w0, #1
    bl _rush_write_f64
    mov w0, #1
    adrp x1, .Ls_x_nl@PAGE
    add x1, x1, .Ls_x_nl@PAGEOFF
    bl _rush_write_cstr

    // =================================================================
    // 3. mpmc_channel_100k (4P/4C, 100,000 msgs)
    // =================================================================
    mov w0, #1
    adrp x1, .Ls_b3_hdr@PAGE
    add x1, x1, .Ls_b3_hdr@PAGEOFF
    bl _rush_write_cstr

    mov x0, #1024
    bl _rush_chan_create
    mov x20, x0                 // ch

    sub sp, sp, #160            // [0..63]=grp, [64..95]=prods, [96..127]=cons, [128..159]=sums
    mov x0, sp
    bl _rush_group_init

    bl _rush_now_ns
    mov x19, x0

    mov x21, #0
    adrp x22, .Lb_mp_cons@PAGE
    add x22, x22, .Lb_mp_cons@PAGEOFF
1:
    cmp x21, #4
    b.hs 2f
    mov x0, sp
    mov x1, x22
    mov x2, x20
    mov x3, #0
    mov x4, #0
    mov x5, #0
    bl _rush_jit_spawn
    add x1, sp, #96
    str x0, [x1, x21, lsl #3]
    add x21, x21, #1
    b 1b
2:
    mov x21, #0
    adrp x22, .Lb_mp_prod@PAGE
    add x22, x22, .Lb_mp_prod@PAGEOFF
3:
    cmp x21, #4
    b.hs 4f
    mov x0, sp
    mov x1, x22
    mov x2, x20
    mov x3, #0
    mov x4, #0
    mov x5, #0
    bl _rush_jit_spawn
    add x1, sp, #64
    str x0, [x1, x21, lsl #3]
    add x21, x21, #1
    b 3b
4:
    add x0, sp, #64
    mov x1, #4
    mov x2, #0
    bl _rush_task_all
    mov x0, x20
    bl _rush_chan_close
    add x0, sp, #96
    mov x1, #4
    add x2, sp, #128
    bl _rush_task_all

    bl _rush_now_ns
    sub x21, x0, x19            // elapsed ns

    ldr x22, [sp, #128]
    ldr x1, [sp, #136]
    add x22, x22, x1
    ldr x1, [sp, #144]
    add x22, x22, x1
    ldr x1, [sp, #152]
    add x22, x22, x1

    mov x0, sp
    bl _rush_group_free_tasks
    mov x0, x20
    bl _rush_chan_free
    add sp, sp, #160

    mov w0, #1
    adrp x1, .Ls_par@PAGE
    add x1, x1, .Ls_par@PAGEOFF
    bl _rush_write_cstr
    mov x0, x21
    bl .Lprint_ms
    mov w0, #1
    adrp x1, .Ls_res@PAGE
    add x1, x1, .Ls_res@PAGEOFF
    bl _rush_write_cstr
    mov w0, #1
    mov x1, x22
    bl _rush_write_i64
    mov w0, #1
    adrp x1, .Ls_rparen_nl@PAGE
    add x1, x1, .Ls_rparen_nl@PAGEOFF
    bl _rush_write_cstr

    mov w0, #1
    adrp x1, .Ls_mpmc@PAGE
    add x1, x1, .Ls_mpmc@PAGEOFF
    bl _rush_write_cstr
    // M msgs/sec = (100000 / 1e6) / (ns / 1e9) = 100 / ms
    ucvtf d1, x21
    adrp x9, .Lf_1e6@PAGE
    add x9, x9, .Lf_1e6@PAGEOFF
    ldr d2, [x9]
    fdiv d3, d1, d2             // ms
    movz x9, #100
    ucvtf d0, x9
    fdiv d0, d0, d3
    mov w0, #1
    bl _rush_write_f64
    mov w0, #1
    adrp x1, .Ls_m_per_s@PAGE
    add x1, x1, .Ls_m_per_s@PAGEOFF
    bl _rush_write_cstr
    ucvtf d0, x21
    adrp x9, .Lf_1e5@PAGE
    add x9, x9, .Lf_1e5@PAGEOFF
    ldr d2, [x9]
    fdiv d0, d0, d2
    mov w0, #1
    bl _rush_write_f64
    mov w0, #1
    adrp x1, .Ls_ns_msg@PAGE
    add x1, x1, .Ls_ns_msg@PAGEOFF
    bl _rush_write_cstr

    // =================================================================
    // 4. neon_vec4_dot_1m (1,000,000 vec4 dots)
    // =================================================================
    mov w0, #1
    adrp x1, .Ls_b4_hdr@PAGE
    add x1, x1, .Ls_b4_hdr@PAGEOFF
    bl _rush_write_cstr

    bl _rush_now_ns
    mov x19, x0
    adrp x20, .Lv4_a@PAGE
    add x20, x20, .Lv4_a@PAGEOFF
    adrp x21, .Lv4_b@PAGE
    add x21, x21, .Lv4_b@PAGEOFF
    movz x22, #0xF, lsl #16
    movk x22, #0x4240           // 1,000,000 = 0xF4240
    fmov d8, xzr
.Lb4_loop:
    mov x0, x20
    mov x1, x21
    bl _rush_simd_vec4_dot
    fadd d8, d8, d0
    subs x22, x22, #1
    b.ne .Lb4_loop
    bl _rush_now_ns
    sub x23, x0, x19            // elapsed ns

    mov w0, #1
    adrp x1, .Ls_dot@PAGE
    add x1, x1, .Ls_dot@PAGEOFF
    bl _rush_write_cstr
    mov x0, x23
    bl .Lprint_ms
    mov w0, #1
    adrp x1, .Ls_nl@PAGE
    add x1, x1, .Ls_nl@PAGEOFF
    bl _rush_write_cstr
    mov w0, #1
    adrp x1, .Ls_mpmc@PAGE
    add x1, x1, .Ls_mpmc@PAGEOFF
    bl _rush_write_cstr
    // ns/dot = elapsed / 1e6
    ucvtf d0, x23
    adrp x9, .Lf_1e6@PAGE
    add x9, x9, .Lf_1e6@PAGEOFF
    ldr d1, [x9]
    fdiv d0, d0, d1
    mov w0, #1
    bl _rush_write_f64
    mov w0, #1
    adrp x1, .Ls_ns_dot@PAGE
    add x1, x1, .Ls_ns_dot@PAGEOFF
    bl _rush_write_cstr

    // =================================================================
    // 5. asm_jit_compile (1,000 JIT builds)
    // =================================================================
    mov w0, #1
    adrp x1, .Ls_b5_hdr@PAGE
    add x1, x1, .Ls_b5_hdr@PAGEOFF
    bl _rush_write_cstr

    adrp x20, .Ls_b5_fma@PAGE
    add x20, x20, .Ls_b5_fma@PAGEOFF
    mov x0, x20
    bl _strlen
    mov x21, x0
    sub sp, sp, #RES_SIZE
    mov x22, #1000
    bl _rush_now_ns
    mov x19, x0
.Lb5_loop:
    mov x0, x20
    mov x1, x21
    mov w2, #0
    mov x3, sp
    bl _rush_asm_eval
    subs x22, x22, #1
    b.ne .Lb5_loop
    bl _rush_now_ns
    sub x23, x0, x19
    ldr x24, [sp, #RES_BYTES_OFF]
    add sp, sp, #RES_SIZE

    mov w0, #1
    adrp x1, .Ls_jit@PAGE
    add x1, x1, .Ls_jit@PAGEOFF
    bl _rush_write_cstr
    mov x0, x23
    bl .Lprint_ms
    mov w0, #1
    adrp x1, .Ls_nl@PAGE
    add x1, x1, .Ls_nl@PAGEOFF
    bl _rush_write_cstr
    mov w0, #1
    adrp x1, .Ls_mpmc@PAGE
    add x1, x1, .Ls_mpmc@PAGEOFF
    bl _rush_write_cstr
    ucvtf d0, x23
    adrp x9, .Lf_1e6@PAGE
    add x9, x9, .Lf_1e6@PAGEOFF
    ldr d1, [x9]
    fdiv d0, d0, d1             // 1000 compiles -> ns / 1e6 = us per compile!
    mov w0, #1
    bl _rush_write_f64
    mov w0, #1
    adrp x1, .Ls_us_cmp@PAGE
    add x1, x1, .Ls_us_cmp@PAGEOFF
    bl _rush_write_cstr
    mov w0, #1
    mov x1, x24
    bl _rush_write_u64
    mov w0, #1
    adrp x1, .Ls_bytes_nl@PAGE
    add x1, x1, .Ls_bytes_nl@PAGEOFF
    bl _rush_write_cstr

    bl _rush_pool_shutdown
    mov w0, #0
    ldp x25, x26, [sp, #64]
    ldp x23, x24, [sp, #48]
    ldp x21, x22, [sp, #32]
    ldp x19, x20, [sp, #16]
    ldp x29, x30, [sp], #80
    ret
