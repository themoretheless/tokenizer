// Rush Pure ARM64 ASM CLI Entry Point
// Usage:
//   rush-asm --isa
//   rush-asm [--disasm] [--threads N] -e '<code...>'
//   rush-asm [--disasm] [--threads N] <script.r>

#include "defs.inc"

.section __TEXT,__cstring,cstring_literals
.align 2
.Ls_flag_isa:       .asciz "--isa"
.Ls_flag_disasm:    .asciz "--disasm"
.Ls_flag_threads:   .asciz "--threads"
.Ls_flag_e:         .asciz "-e"
.Ls_flag_h:         .asciz "-h"
.Ls_flag_help:      .asciz "--help"

.Ls_usage:
    .asciz "Usage:\n  rush-asm --isa\n  rush-asm [--disasm] [--threads N] -e '<expr>'\n  rush-asm [--disasm] [--threads N] <script.r>\n"
.Ls_err_read:       .asciz "rush-asm: failed to read file\n"
.Ls_err_eval:       .asciz "rush-asm: compile/runtime error\n"
.Ls_nl:             .asciz "\n"

.section __TEXT,__text,regular,pure_instructions
.align 2

// int _main(int x0_argc, char **x1_argv)
.globl _main
_main:
    stp x29, x30, [sp, #-80]!
    mov x29, sp
    stp x19, x20, [sp, #16]
    stp x21, x22, [sp, #32]
    stp x23, x24, [sp, #48]
    stp x25, x26, [sp, #64]

    mov w19, w0                 // argc
    mov x20, x1                 // argv
    mov w21, #0                 // flags (bit 0 = --disasm)
    mov x22, #0                 // -e inline code ptr
    mov x23, #0                 // file path ptr
    mov w24, #0                 // show isa flag

    cmp w19, #2
    b.lt .Lusage

    mov w25, #1                 // i = 1
.Larg_loop:
    cmp w25, w19
    b.hs .Largs_done
    ldr x26, [x20, w25, uxtw #3]

    mov x0, x26
    adrp x1, .Ls_flag_isa@PAGE
    add x1, x1, .Ls_flag_isa@PAGEOFF
    bl _strcmp
    cbnz w0, 1f
    mov w24, #1
    b .Larg_next
1:
    mov x0, x26
    adrp x1, .Ls_flag_disasm@PAGE
    add x1, x1, .Ls_flag_disasm@PAGEOFF
    bl _strcmp
    cbnz w0, 2f
    orr w21, w21, #1
    b .Larg_next
2:
    mov x0, x26
    adrp x1, .Ls_flag_h@PAGE
    add x1, x1, .Ls_flag_h@PAGEOFF
    bl _strcmp
    cbz w0, .Lusage
    mov x0, x26
    adrp x1, .Ls_flag_help@PAGE
    add x1, x1, .Ls_flag_help@PAGEOFF
    bl _strcmp
    cbz w0, .Lusage

    mov x0, x26
    adrp x1, .Ls_flag_threads@PAGE
    add x1, x1, .Ls_flag_threads@PAGEOFF
    bl _strcmp
    cbnz w0, 3f
    add w25, w25, #1
    cmp w25, w19
    b.hs .Lusage
    ldr x0, [x20, w25, uxtw #3]
    bl _atoi
    bl _rush_set_threads
    b .Larg_next
3:
    mov x0, x26
    adrp x1, .Ls_flag_e@PAGE
    add x1, x1, .Ls_flag_e@PAGEOFF
    bl _strcmp
    cbnz w0, 4f
    add w25, w25, #1
    cmp w25, w19
    b.hs .Lusage
    ldr x22, [x20, w25, uxtw #3]
    b .Larg_next
4:
    mov x23, x26
.Larg_next:
    add w25, w25, #1
    b .Larg_loop

.Largs_done:
    cbz w24, .Lrun_code
    bl _rush_isa_report
    cbnz x22, .Lrun_code
    cbnz x23, .Lrun_code
    mov w0, #0
    b .Lexit

.Lrun_code:
    mov x25, #0                 // need_free_src = 0
    cbz x22, .Lfrom_file
    mov x0, x22
    bl _strlen
    mov x24, x0                 // src_len
    b .Ldo_eval

.Lfrom_file:
    cbz x23, .Lusage
    sub sp, sp, #16
    mov x0, x23
    mov x1, sp
    bl _rush_read_file
    ldr x24, [sp], #16
    cbz x0, .Lerr_read
    mov x22, x0
    mov x25, #1                 // need_free_src = 1

.Ldo_eval:
    sub sp, sp, #RES_SIZE
    mov x0, x22
    mov x1, x24
    mov w2, w21
    mov x3, sp
    bl _rush_asm_eval
    mov w26, w0

    cbz x25, 1f
    mov x0, x22
    bl _free
1:
    cbnz w26, .Lerr_eval_sp

    ldr x0, [sp, #RES_TY_OFF]
    cmp x0, #TY_FLOAT
    b.ne .Lprt_int
    ldr d0, [sp, #RES_VAL_OFF]
    mov w0, #1
    bl _rush_write_f64
    b .Lprt_nl
.Lprt_int:
    ldr x1, [sp, #RES_VAL_OFF]
    mov w0, #1
    bl _rush_write_i64
.Lprt_nl:
    mov w0, #1
    adrp x1, .Ls_nl@PAGE
    add x1, x1, .Ls_nl@PAGEOFF
    bl _rush_write_cstr
    add sp, sp, #RES_SIZE

    bl _rush_pool_shutdown
    mov w0, #0
    b .Lexit

.Lerr_read:
    mov w0, #2
    adrp x1, .Ls_err_read@PAGE
    add x1, x1, .Ls_err_read@PAGEOFF
    bl _rush_write_cstr
    mov w0, #1
    b .Lexit

.Lerr_eval_sp:
    add sp, sp, #RES_SIZE
    mov w0, #2
    adrp x1, .Ls_err_eval@PAGE
    add x1, x1, .Ls_err_eval@PAGEOFF
    bl _rush_write_cstr
    bl _rush_pool_shutdown
    mov w0, #1
    b .Lexit

.Lusage:
    mov w0, #1
    adrp x1, .Ls_usage@PAGE
    add x1, x1, .Ls_usage@PAGEOFF
    bl _rush_write_cstr
    mov w0, #1

.Lexit:
    ldp x25, x26, [sp, #64]
    ldp x23, x24, [sp, #48]
    ldp x21, x22, [sp, #32]
    ldp x19, x20, [sp, #16]
    ldp x29, x30, [sp], #80
    ret
