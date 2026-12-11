#include "defs.inc"

.section __TEXT,__text,regular,pure_instructions
.p2align 2

// void _rush_write_buf(int fd, const void *buf, size_t len)
.globl _rush_write_buf
_rush_write_buf:
    stp x29, x30, [sp, #-16]!
    mov x29, sp
    bl _write
    ldp x29, x30, [sp], #16
    ret

// void _rush_write_cstr(int fd, const char *s)
.globl _rush_write_cstr
_rush_write_cstr:
    cbz x1, .Lwc_done
    mov x9, x1
.Lwc_len:
    ldrb w10, [x9], #1
    cbnz w10, .Lwc_len
    sub x2, x9, x1
    sub x2, x2, #1
    cbz x2, .Lwc_done
    b _write
.Lwc_done:
    ret

// void _rush_write_u64(int fd, uint64_t val)
.globl _rush_write_u64
_rush_write_u64:
    stp x29, x30, [sp, #-48]!
    mov x29, sp
    add x9, sp, #48
    mov x10, #10
    cbnz x1, .Lwu_loop
    mov w11, #'0'
    strb w11, [x9, #-1]!
    b .Lwu_emit
.Lwu_loop:
    udiv x11, x1, x10
    msub x12, x11, x10, x1
    add w12, w12, #'0'
    strb w12, [x9, #-1]!
    mov x1, x11
    cbnz x1, .Lwu_loop
.Lwu_emit:
    add x10, sp, #48
    sub x2, x10, x9
    mov x1, x9
    bl _write
    ldp x29, x30, [sp], #48
    ret

// void _rush_write_i64(int fd, int64_t val)
.globl _rush_write_i64
_rush_write_i64:
    stp x29, x30, [sp, #-48]!
    mov x29, sp
    add x9, sp, #48
    mov x10, #10
    mov x13, #0             // is_neg
    cmp x1, #0
    b.ge .Lwi_pos
    mov x13, #1
    neg x1, x1              // safe for INT64_MIN since we loop on unsigned udiv
.Lwi_pos:
    cbnz x1, .Lwi_loop
    mov w11, #'0'
    strb w11, [x9, #-1]!
    b .Lwi_emit
.Lwi_loop:
    udiv x11, x1, x10
    msub x12, x11, x10, x1
    add w12, w12, #'0'
    strb w12, [x9, #-1]!
    mov x1, x11
    cbnz x1, .Lwi_loop
    cbz x13, .Lwi_emit
    mov w11, #'-'
    strb w11, [x9, #-1]!
.Lwi_emit:
    add x10, sp, #48
    sub x2, x10, x9
    mov x1, x9
    bl _write
    ldp x29, x30, [sp], #48
    ret

// void _rush_write_f64(int fd, double val)
.globl _rush_write_f64
_rush_write_f64:
    stp x29, x30, [sp, #-80]!
    mov x29, sp
    stp x19, x20, [sp, #16]
    mov x19, x0             // fd
    fmov x9, d0
    // Check NaN/Inf via exponent bits [62:52] == 0x7FF
    lsr x10, x9, #52
    and x10, x10, #0x7FF
    cmp x10, #0x7FF
    b.ne .Lwf_finite
    lsl x11, x9, #12
    cbnz x11, .Lwf_nan
    tst x9, #(1 << 63)
    b.eq .Lwf_pinf
    adrp x1, .Lstr_ninf@PAGE
    add x1, x1, .Lstr_ninf@PAGEOFF
    mov x0, x19
    bl _rush_write_cstr
    b .Lwf_done
.Lwf_pinf:
    adrp x1, .Lstr_inf@PAGE
    add x1, x1, .Lstr_inf@PAGEOFF
    mov x0, x19
    bl _rush_write_cstr
    b .Lwf_done
.Lwf_nan:
    adrp x1, .Lstr_nan@PAGE
    add x1, x1, .Lstr_nan@PAGEOFF
    mov x0, x19
    bl _rush_write_cstr
    b .Lwf_done
.Lwf_finite:
    fcmp d0, #0.0
    b.ge .Lwf_nonneg
    adrp x1, .Lstr_minus@PAGE
    add x1, x1, .Lstr_minus@PAGEOFF
    mov x0, x19
    bl _rush_write_cstr
    fabs d0, d0
.Lwf_nonneg:
    frintz d1, d0           // integer part
    fcvtzs x20, d1          // integer u64 (fits standard prints)
    fsub d2, d0, d1         // frac [0, 1)
    adrp x9, .Lconst_1e6@PAGE
    ldr d3, [x9, .Lconst_1e6@PAGEOFF]
    fmul d2, d2, d3
    frintn d2, d2
    fcvtzs x9, d2           // frac in [0..1000000]
    movz x10, #0x4240
    movk x10, #0x000F, lsl #16
    cmp x9, x10
    b.lt .Lwf_no_carry
    sub x9, x9, x10
    add x20, x20, #1
.Lwf_no_carry:
    str x9, [sp, #32]
    mov x0, x19
    mov x1, x20
    bl _rush_write_u64
    ldr x9, [sp, #32]
    cbz x9, .Lwf_done
    // Format 6 digits into sp+48..sp+53, strip trailing zeros
    add x10, sp, #48
    movz x11, #0x86A0
    movk x11, #0x0001, lsl #16
    mov x12, #10
    mov x13, #0             // last nonzero index + 1
    mov x14, #0
.Lwf_floop:
    udiv x15, x9, x11
    msub x9, x15, x11, x9
    add w15, w15, #'0'
    strb w15, [x10, x14]
    cmp w15, #'0'
    b.eq .Lwf_fzero
    add x13, x14, #1
.Lwf_fzero:
    udiv x11, x11, x12
    add x14, x14, #1
    cmp x14, #6
    b.lt .Lwf_floop
    // Write '.'
    str x13, [sp, #40]
    adrp x1, .Lstr_dot@PAGE
    add x1, x1, .Lstr_dot@PAGEOFF
    mov x0, x19
    bl _rush_write_cstr
    mov x0, x19
    add x1, sp, #48
    ldr x2, [sp, #40]
    bl _write
.Lwf_done:
    ldp x19, x20, [sp, #16]
    ldp x29, x30, [sp], #80
    ret

// void _rush_write_hex32(int fd, uint32_t val)
.globl _rush_write_hex32
_rush_write_hex32:
    stp x29, x30, [sp, #-32]!
    mov x29, sp
    add x9, sp, #16
    mov w10, #28
    adrp x11, .Lhex_tbl@PAGE
    add x11, x11, .Lhex_tbl@PAGEOFF
.Lwh_loop:
    lsr w12, w1, w10
    and w12, w12, #0xF
    ldrb w13, [x11, x12]
    strb w13, [x9], #1
    subs w10, w10, #4
    b.ge .Lwh_loop
    add x1, sp, #16
    mov x2, #8
    bl _write
    ldp x29, x30, [sp], #32
    ret

// uint64_t _rush_now_ns(void)
.globl _rush_now_ns
_rush_now_ns:
    mov w0, #SYS_CLOCK_MONOTONIC_RAW
    b _clock_gettime_nsec_np

// char *_rush_read_file(const char *path, size_t *out_len)
.globl _rush_read_file
_rush_read_file:
    stp x29, x30, [sp, #-64]!
    mov x29, sp
    stp x19, x20, [sp, #16]
    stp x21, x22, [sp, #32]
    mov x19, x1             // out_len
    mov w1, #SYS_O_RDONLY
    bl _open
    cmp w0, #0
    b.lt .Lrf_fail
    mov w20, w0             // fd
    mov w0, w20
    mov x1, #0
    mov w2, #SYS_SEEK_END
    bl _lseek
    cmp x0, #0
    b.lt .Lrf_close_fail
    mov x21, x0             // size
    mov w0, w20
    mov x1, #0
    mov w2, #SYS_SEEK_SET
    bl _lseek
    add x0, x21, #1
    bl _malloc
    cbz x0, .Lrf_close_fail
    mov x22, x0             // buf
    cbz x21, .Lrf_zero
    mov w0, w20
    mov x1, x22
    mov x2, x21
    bl _read
    cmp x0, #0
    b.lt .Lrf_free_fail
    strb wzr, [x22, x0]
    cbz x19, .Lrf_ok
    str x0, [x19]
    b .Lrf_ok
.Lrf_zero:
    strb wzr, [x22]
    cbz x19, .Lrf_ok
    str xzr, [x19]
.Lrf_ok:
    mov w0, w20
    bl _close
    mov x0, x22
    b .Lrf_ret
.Lrf_free_fail:
    mov x0, x22
    bl _free
.Lrf_close_fail:
    mov w0, w20
    bl _close
.Lrf_fail:
    mov x0, #0
.Lrf_ret:
    ldp x21, x22, [sp, #32]
    ldp x19, x20, [sp, #16]
    ldp x29, x30, [sp], #64
    ret

// static int sysctl_i32(const char *name)
.Lsysctl_i32:
    stp x29, x30, [sp, #-32]!
    mov x29, sp
    str wzr, [sp, #16]
    mov x1, #4
    str x1, [sp, #24]
    add x1, sp, #16         // oldp
    add x2, sp, #24         // oldlenp
    mov x3, #0              // newp
    mov x4, #0              // newlen
    bl _sysctlbyname
    cbnz w0, .Lsi_zero
    ldr w0, [sp, #16]
    b .Lsi_ret
.Lsi_zero:
    mov w0, #0
.Lsi_ret:
    ldp x29, x30, [sp], #32
    ret

// void _rush_isa_report(void)
.globl _rush_isa_report
_rush_isa_report:
    stp x29, x30, [sp, #-112]!
    mov x29, sp
    stp x19, x20, [sp, #16]

    // Header
    mov w0, #1
    adrp x1, .Lisa_hdr@PAGE
    add x1, x1, .Lisa_hdr@PAGEOFF
    bl _rush_write_cstr

    // CPU brand
    mov x9, #64
    str x9, [sp, #32]
    strb wzr, [sp, #40]
    adrp x0, .Lsys_brand@PAGE
    add x0, x0, .Lsys_brand@PAGEOFF
    add x1, sp, #40
    add x2, sp, #32
    mov x3, #0
    mov x4, #0
    bl _sysctlbyname
    mov w0, #1
    add x1, sp, #40
    bl _rush_write_cstr

    mov w0, #1
    adrp x1, .Lisa_nl_cores@PAGE
    add x1, x1, .Lisa_nl_cores@PAGEOFF
    bl _rush_write_cstr

    adrp x0, .Lsys_ncpu@PAGE
    add x0, x0, .Lsys_ncpu@PAGEOFF
    bl .Lsysctl_i32
    mov x1, x0
    mov w0, #1
    bl _rush_write_i64

    mov w0, #1
    adrp x1, .Lisa_feat_neon@PAGE
    add x1, x1, .Lisa_feat_neon@PAGEOFF
    bl _rush_write_cstr
    adrp x0, .Lsys_neon@PAGE
    add x0, x0, .Lsys_neon@PAGEOFF
    bl .Lsysctl_i32
    mov x1, x0
    mov w0, #1
    bl _rush_write_i64

    mov w0, #1
    adrp x1, .Lisa_feat_lse@PAGE
    add x1, x1, .Lisa_feat_lse@PAGEOFF
    bl _rush_write_cstr
    adrp x0, .Lsys_lse@PAGE
    add x0, x0, .Lsys_lse@PAGEOFF
    bl .Lsysctl_i32
    mov x1, x0
    mov w0, #1
    bl _rush_write_i64

    mov w0, #1
    adrp x1, .Lisa_feat_crc@PAGE
    add x1, x1, .Lisa_feat_crc@PAGEOFF
    bl _rush_write_cstr
    adrp x0, .Lsys_crc@PAGE
    add x0, x0, .Lsys_crc@PAGEOFF
    bl .Lsysctl_i32
    mov x1, x0
    mov w0, #1
    bl _rush_write_i64

    mov w0, #1
    adrp x1, .Lisa_feat_sme@PAGE
    add x1, x1, .Lisa_feat_sme@PAGEOFF
    bl _rush_write_cstr
    adrp x0, .Lsys_sme@PAGE
    add x0, x0, .Lsys_sme@PAGEOFF
    bl .Lsysctl_i32
    mov x1, x0
    mov w0, #1
    bl _rush_write_i64

    mov w0, #1
    adrp x1, .Lisa_end@PAGE
    add x1, x1, .Lisa_end@PAGEOFF
    bl _rush_write_cstr

    ldp x19, x20, [sp, #16]
    ldp x29, x30, [sp], #112
    ret

.section __TEXT,__const
.p2align 3
.Lconst_1e6:
    .double 1000000.0
.Lhex_tbl:
    .ascii "0123456789abcdef"
.Lstr_minus:
    .asciz "-"
.Lstr_dot:
    .asciz "."
.Lstr_inf:
    .asciz "inf"
.Lstr_ninf:
    .asciz "-inf"
.Lstr_nan:
    .asciz "nan"
.Lisa_hdr:
    .asciz "Rush Pure-ASM ISA Report (100% ARM64 .S)\n  cpu:        "
.Lisa_nl_cores:
    .asciz "\n  cores:      "
.Lisa_feat_neon:
    .asciz "\n  ISA:        NEON="
.Lisa_feat_lse:
    .asciz " LSE="
.Lisa_feat_crc:
    .asciz " CRC32="
.Lisa_feat_sme:
    .asciz " SME="
.Lisa_end:
    .asciz " FMA=1 MAP_JIT=1\n"
.Lsys_brand:
    .asciz "machdep.cpu.brand_string"
.Lsys_ncpu:
    .asciz "hw.ncpu"
.Lsys_neon:
    .asciz "hw.optional.neon"
.Lsys_lse:
    .asciz "hw.optional.arm.FEAT_LSE"
.Lsys_crc:
    .asciz "hw.optional.arm.FEAT_CRC32"
.Lsys_sme:
    .asciz "hw.optional.arm.FEAT_SME"
