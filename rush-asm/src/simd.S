#include "defs.inc"

.section __TEXT,__text,regular,pure_instructions
.p2align 2

// uint64_t _rush_crc32_hash(const char *s, size_t len)
// Hardware ARMv8 CRC32C (crc32cx + crc32cb) mixed to 64-bit hash
.globl _rush_crc32_hash
_rush_crc32_hash:
    mvn w8, wzr
    movz x9, #0x79B9
    movk x9, #0x9E37, lsl #16
    eor x9, x1, x9
    crc32cx w8, w8, x9
    cbz x1, .Lcrc_fin
.Lcrc_8:
    cmp x1, #8
    b.lo .Lcrc_1
    ldr x10, [x0], #8
    crc32cx w8, w8, x10
    sub x1, x1, #8
    b .Lcrc_8
.Lcrc_1:
    cbz x1, .Lcrc_fin
    ldrb w10, [x0], #1
    crc32cb w8, w8, w10
    sub x1, x1, #1
    b .Lcrc_1
.Lcrc_fin:
    mvn w8, w8
    uxtw x0, w8
    lsl x9, x0, #32
    orr x0, x0, x9
    ret

// size_t _rush_simd_skip_ws(const char *src, size_t len, size_t pos)
// ARM64 NEON 16B/step whitespace scanner (' ', '\t', '\r', '\n')
.globl _rush_simd_skip_ws
_rush_simd_skip_ws:
    movi v1.16b, #0x20      // ' '
    movi v2.16b, #0x09      // '\t'
    movi v3.16b, #0x0D      // '\r'
    movi v4.16b, #0x0A      // '\n'
.Lws_vec:
    add x9, x2, #16
    cmp x9, x1
    b.hi .Lws_tail
    add x10, x0, x2
    ld1 {v0.16b}, [x10]
    cmeq v5.16b, v0.16b, v1.16b
    cmeq v6.16b, v0.16b, v2.16b
    orr v5.16b, v5.16b, v6.16b
    cmeq v6.16b, v0.16b, v3.16b
    orr v5.16b, v5.16b, v6.16b
    cmeq v6.16b, v0.16b, v4.16b
    orr v5.16b, v5.16b, v6.16b
    mvn v5.16b, v5.16b
    shrn v6.8b, v5.8h, #4
    fmov x11, d6
    cbnz x11, .Lws_found
    mov x2, x9
    b .Lws_vec
.Lws_found:
    rbit x11, x11
    clz x11, x11
    add x0, x2, x11, lsr #2
    ret
.Lws_tail:
    cmp x2, x1
    b.hs .Lws_done
    ldrb w10, [x0, x2]
    cmp w10, #0x20
    b.eq .Lws_adv
    cmp w10, #0x09
    b.eq .Lws_adv
    cmp w10, #0x0A
    b.eq .Lws_adv
    cmp w10, #0x0D
    b.eq .Lws_adv
    b .Lws_done
.Lws_adv:
    add x2, x2, #1
    b .Lws_tail
.Lws_done:
    mov x0, x2
    ret

// size_t _rush_simd_scan_ident(const char *src, size_t len, size_t pos)
// ARM64 NEON 16B/step identifier continuation scanner [A-Za-z0-9_]
.globl _rush_simd_scan_ident
_rush_simd_scan_ident:
    movi v1.16b, #97        // 'a'
    movi v2.16b, #25        // 'z' - 'a'
    movi v3.16b, #65        // 'A'
    movi v4.16b, #48        // '0'
    movi v7.16b, #9         // '9' - '0'
    movi v16.16b, #95       // '_'
.Lid_vec:
    add x9, x2, #16
    cmp x9, x1
    b.hi .Lid_tail
    add x10, x0, x2
    ld1 {v0.16b}, [x10]
    sub v17.16b, v0.16b, v1.16b
    cmhs v5.16b, v2.16b, v17.16b
    sub v17.16b, v0.16b, v3.16b
    cmhs v6.16b, v2.16b, v17.16b
    orr v5.16b, v5.16b, v6.16b
    sub v17.16b, v0.16b, v4.16b
    cmhs v6.16b, v7.16b, v17.16b
    orr v5.16b, v5.16b, v6.16b
    cmeq v6.16b, v0.16b, v16.16b
    orr v5.16b, v5.16b, v6.16b
    mvn v5.16b, v5.16b
    shrn v6.8b, v5.8h, #4
    fmov x11, d6
    cbnz x11, .Lid_found
    mov x2, x9
    b .Lid_vec
.Lid_found:
    rbit x11, x11
    clz x11, x11
    add x0, x2, x11, lsr #2
    ret
.Lid_tail:
    cmp x2, x1
    b.hs .Lid_done
    ldrb w10, [x0, x2]
    sub w11, w10, #'a'
    cmp w11, #25
    b.ls .Lid_adv
    sub w11, w10, #'A'
    cmp w11, #25
    b.ls .Lid_adv
    sub w11, w10, #'0'
    cmp w11, #9
    b.ls .Lid_adv
    cmp w10, #'_'
    b.eq .Lid_adv
    b .Lid_done
.Lid_adv:
    add x2, x2, #1
    b .Lid_tail
.Lid_done:
    mov x0, x2
    ret

// double _rush_simd_vec4_dot(const double *a, const double *b)
.globl _rush_simd_vec4_dot
_rush_simd_vec4_dot:
    ldp q0, q1, [x0]
    ldp q2, q3, [x1]
    fmul v0.2d, v0.2d, v2.2d
    fmla v0.2d, v1.2d, v3.2d
    faddp d0, v0.2d
    ret

// void _rush_simd_vec4_add(double *out, const double *a, const double *b)
.globl _rush_simd_vec4_add
_rush_simd_vec4_add:
    ldp q0, q1, [x1]
    ldp q2, q3, [x2]
    fadd v0.2d, v0.2d, v2.2d
    fadd v1.2d, v1.2d, v3.2d
    stp q0, q1, [x0]
    ret

// void _rush_simd_vec4_fma(double *out, const double *a, const double *b, const double *c)
// out = c + a * b
.globl _rush_simd_vec4_fma
_rush_simd_vec4_fma:
    ldp q0, q1, [x3]
    ldp q2, q3, [x1]
    ldp q4, q5, [x2]
    fmla v0.2d, v2.2d, v4.2d
    fmla v1.2d, v3.2d, v5.2d
    stp q0, q1, [x0]
    ret

// double _rush_simd_f64_sum(const double *arr, size_t n)
.globl _rush_simd_f64_sum
_rush_simd_f64_sum:
    movi v0.2d, #0
    movi v1.2d, #0
    movi v2.2d, #0
    movi v3.2d, #0
    cmp x1, #8
    b.lo .Lfsum_2
.Lfsum_8:
    ldp q4, q5, [x0], #32
    ldp q6, q7, [x0], #32
    fadd v0.2d, v0.2d, v4.2d
    fadd v1.2d, v1.2d, v5.2d
    fadd v2.2d, v2.2d, v6.2d
    fadd v3.2d, v3.2d, v7.2d
    sub x1, x1, #8
    cmp x1, #8
    b.hs .Lfsum_8
.Lfsum_2:
    fadd v0.2d, v0.2d, v1.2d
    fadd v2.2d, v2.2d, v3.2d
    fadd v0.2d, v0.2d, v2.2d
    faddp d0, v0.2d
.Lfsum_1:
    cbz x1, .Lfsum_ret
    ldr d4, [x0], #8
    fadd d0, d0, d4
    sub x1, x1, #1
    b .Lfsum_1
.Lfsum_ret:
    ret
