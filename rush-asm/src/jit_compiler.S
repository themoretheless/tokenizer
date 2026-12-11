// Rush Pure ARM64 Assembly Direct JIT Compiler
// Zero C dependencies. Recursive-descent parser + direct ARM64 emitter:
// - Int64 & IEEE-754 Float64 with mixed-type promotion
// - Hardware FMA fusion (fmadd d0, d1, d0, d2 / fmsub d0, d1, d0, d2)
// - Call-site specialization for untyped fn / async fn (int & float)
// - Multi-core spawn, await, task_all, task_race, chan, send, recv, close
// - Multi-core pipeline kernels: range_iter(a, b) | map(...) | filter(...) | par_sum() / par_count() / sum() / count()
// - Multi-core par_for(a, b, i => { ... })
// - MAP_JIT + W^X toggle + I-cache invalidation + built-in ARM64 disassembler

#include "defs.inc"

// Compiler state layout (32768 bytes, x19 always holds RushComp*)
#define COMP_TOKS               0
#define COMP_TOK_CNT            8
#define COMP_POS                16
#define COMP_CODE               24
#define COMP_MAIN_LEN           32
#define COMP_FN_LEN             40
#define COMP_IS_FN              48
#define COMP_ERR                56
#define COMP_MAIN_RET_TY        64
#define COMP_FN_RET_TY          72
#define COMP_FN_RET_PATCH_PTR   80
#define COMP_FN_RET_NPATCH      88
#define COMP_SCOPE_PTR          96
#define COMP_SCOPE_N            104
#define COMP_PARENT_PTR         112
#define COMP_PARENT_N           120
#define COMP_CAP_PTR            128
#define COMP_CAP_N              136
#define COMP_LOOP_PATCH_PTR     144
#define COMP_LOOP_NPATCH        152

#define COMP_FNS_OFF            256
#define FNDEF_HASH_OFF          0
#define FNDEF_PTR_OFF           8
#define FNDEF_LEN_OFF           16
#define FNDEF_ASYNC_OFF         20
#define FNDEF_TOK_OFF           24
#define FNDEF_NPARAMS_OFF       32
#define FNDEF_SIZE              64
#define MAX_FNS                 128
#define COMP_NFNS               8448

#define COMP_SPECS_OFF          8456
#define FNSPEC_FN_OFF           0
#define FNSPEC_MASK_OFF         4
#define FNSPEC_CODE_OFF         8
#define FNSPEC_RET_TY_OFF       16
#define FNSPEC_END_OFF          24
#define FNSPEC_SIZE             32
#define MAX_SPECS               128
#define COMP_NSPECS             12552

#define COMP_RELOCS_OFF         12560
#define RELOC_PATCH_OFF         0
#define RELOC_SPEC_OFF          8
#define RELOC_KIND_OFF          16
#define RELOC_SIZE              32
#define MAX_RELOCS              512
#define COMP_NRELOCS            28944

#define COMP_MAIN_LOCALS_OFF    28952
#define LOC_HASH_OFF            0
#define LOC_PTR_OFF             8
#define LOC_LEN_OFF             16
#define LOC_TY_OFF              20
#define LOC_SLOT_OFF            24
#define LOC_SIZE                32
#define MAX_LOCALS              64

#define COMP_SIZE               32768

#define FN_REGION_START_WORD    65536
#define MAX_CODE_WORDS          131072
#define MAP_JIT_BYTES           524288

#define RELOC_BL                0
#define RELOC_ADR_X1            1
#define RELOC_ADR_X0            2

// Pipeline stage (32 bytes)
#define STG_KIND_OFF            0   // 1=map, 2=filter
#define STG_PARAM_PTR_OFF       8
#define STG_PARAM_LEN_OFF       16
#define STG_PARAM_HASH_OFF      24
#define STG_BODY_TOK_OFF        32
#define STG_SIZE                40

.section __TEXT,__cstring,cstring_literals
.align 2
.Ls_range_iter:     .asciz "range_iter"
.Ls_par_for:        .asciz "par_for"
.Ls_par_sum:        .asciz "par_sum"
.Ls_par_count:      .asciz "par_count"
.Ls_sum:            .asciz "sum"
.Ls_count:          .asciz "count"
.Ls_map:            .asciz "map"
.Ls_filter:         .asciz "filter"
.Ls_chan:           .asciz "chan"
.Ls_send:           .asciz "send"
.Ls_recv:           .asciz "recv"
.Ls_try_recv:       .asciz "try_recv"
.Ls_close:          .asciz "close"
.Ls_num_threads:    .asciz "num_threads"
.Ls_task_all:       .asciz "task_all"
.Ls_task_race:      .asciz "task_race"
.Ls_int:            .asciz "int"
.Ls_float:          .asciz "float"
.Ls_sqrt:           .asciz "sqrt"
.Ls_abs:            .asciz "abs"

.Ls_disasm_hdr:     .asciz "=== ARM64 JIT Disassembly ===\n"
.Ls_disasm_main:    .asciz "<main>:\n"
.Ls_disasm_fn:      .asciz "<fn "
.Ls_disasm_fn_end:  .asciz ">:\n"
.Ls_disasm_pre:     .asciz "  0x"
.Ls_disasm_sep:     .asciz ":  "
.Ls_disasm_nl:      .asciz "\n"

.Ls_mn_nop:         .asciz "nop"
.Ls_mn_ret:         .asciz "ret"
.Ls_mn_blr16:       .asciz "blr x16"
.Ls_mn_stp_fp:      .asciz "stp x29, x30, [sp, #-16]!"
.Ls_mn_ldp_fp:      .asciz "ldp x29, x30, [sp], #16"
.Ls_mn_stp_19:      .asciz "stp x19, x20, [sp, #-16]!"
.Ls_mn_ldp_19:      .asciz "ldp x19, x20, [sp], #16"
.Ls_mn_mov_fp:      .asciz "mov x29, sp"
.Ls_mn_mov_sp:      .asciz "mov sp, x29"
.Ls_mn_mov_19_0:    .asciz "mov x19, x0"
.Ls_mn_push_x0:     .asciz "str x0, [sp, #-16]!"
.Ls_mn_pop_x0:      .asciz "ldr x0, [sp], #16"
.Ls_mn_pop_x1:      .asciz "ldr x1, [sp], #16"
.Ls_mn_pop_x2:      .asciz "ldr x2, [sp], #16"
.Ls_mn_push_d0:     .asciz "str d0, [sp, #-16]!"
.Ls_mn_pop_d1:      .asciz "ldr d1, [sp], #16"
.Ls_mn_pop_d2:      .asciz "ldr d2, [sp], #16"
.Ls_mn_add:         .asciz "add x0, x1, x0"
.Ls_mn_sub:         .asciz "sub x0, x1, x0"
.Ls_mn_mul:         .asciz "mul x0, x1, x0"
.Ls_mn_add_imm:     .asciz "add x0, x0, #imm"
.Ls_mn_sub_imm:     .asciz "sub x0, x0, #imm"
.Ls_mn_cmp_imm:     .asciz "cmp x0, #imm"
.Ls_mn_cset:        .asciz "cset x0, cond"
.Ls_mn_ldur_x:      .asciz "ldur x0, [x29, #-off]"
.Ls_mn_stur_x:      .asciz "stur xr, [x29, #-off]"
.Ls_mn_ldur_d:      .asciz "ldur d0, [x29, #-off]"
.Ls_mn_stur_d:      .asciz "stur d0, [x29, #-off]"
.Ls_mn_fadd:        .asciz "fadd d0, d1, d0"
.Ls_mn_fsub:        .asciz "fsub d0, d1, d0"
.Ls_mn_fmul:        .asciz "fmul d0, d1, d0"
.Ls_mn_fdiv:        .asciz "fdiv d0, d1, d0"
.Ls_mn_fmadd:       .asciz "fmadd d0, d1, d0, d2"
.Ls_mn_fmsub:       .asciz "fmsub d0, d1, d0, d2"
.Ls_mn_fmov_xd:     .asciz "fmov x0, d0"
.Ls_mn_fmov_dx:     .asciz "fmov d0, x0"
.Ls_mn_scvtf:       .asciz "scvtf d0, x0"
.Ls_mn_cmp_x1_x0:   .asciz "cmp x1, x0"
.Ls_mn_b:           .asciz "b <target>"
.Ls_mn_bl:          .asciz "bl <target>"
.Ls_mn_cbz:         .asciz "cbz x0, <target>"
.Ls_mn_cbnz:        .asciz "cbnz x0, <target>"
.Ls_mn_bcond:       .asciz "b.cond <target>"
.Ls_mn_sub_sp:      .asciz "sub sp, sp, #frame"
.Ls_mn_sub_fp:      .asciz "sub x9, x29, #off"
.Ls_mn_movimm:      .asciz "movz/movk imm"
.Ls_mn_word:        .asciz ".word 0x"

.section __TEXT,__text,regular,pure_instructions
.align 2

// =========================================================================
// Token & Emitter Helpers (x19 = RushComp*)
// =========================================================================

// x0 = current token ptr (or last EOF token)
.Lcur_tok:
    ldr x1, [x19, #COMP_POS]
    ldr x2, [x19, #COMP_TOK_CNT]
    cmp x1, x2
    b.lo 1f
    sub x1, x2, #1
1:
    ldr x0, [x19, #COMP_TOKS]
    lsl x1, x1, #5
    add x0, x0, x1
    ret

// w0 = current token kind
.Lpeek_kind:
    ldr x1, [x19, #COMP_POS]
    ldr x2, [x19, #COMP_TOK_CNT]
    cmp x1, x2
    b.lo 1f
    mov w0, #TOK_EOF
    ret
1:
    ldr x0, [x19, #COMP_TOKS]
    lsl x1, x1, #5
    ldr w0, [x0, x1]
    ret

// x0 = token at (pos + w0_delta), NULL if out of range
.Lpeek_at:
    ldr x1, [x19, #COMP_POS]
    add x1, x1, w0, uxtw
    ldr x2, [x19, #COMP_TOK_CNT]
    cmp x1, x2
    b.lo 1f
    mov x0, #0
    ret
1:
    ldr x0, [x19, #COMP_TOKS]
    lsl x1, x1, #5
    add x0, x0, x1
    ret

// w0 = kind at (pos + 1)
.Lpeek_next_kind:
    mov w0, #1
    stp x29, x30, [sp, #-16]!
    mov x29, sp
    bl .Lpeek_at
    cbz x0, 1f
    ldr w0, [x0, #TOK_KIND_OFF]
    ldp x29, x30, [sp], #16
    ret
1:
    mov w0, #TOK_EOF
    ldp x29, x30, [sp], #16
    ret

.Ladvance:
    ldr x0, [x19, #COMP_POS]
    ldr x1, [x19, #COMP_TOK_CNT]
    cmp x0, x1
    b.hs 1f
    add x0, x0, #1
    str x0, [x19, #COMP_POS]
1:
    ret

// w0 = expected kind -> w0 = 1 matched & advanced, 0 otherwise
.Lmatch:
    stp x29, x30, [sp, #-32]!
    mov x29, sp
    str x20, [sp, #16]
    mov w20, w0
    bl .Lpeek_kind
    cmp w0, w20
    b.ne 1f
    bl .Ladvance
    mov w0, #1
    ldr x20, [sp, #16]
    ldp x29, x30, [sp], #32
    ret
1:
    mov w0, #0
    ldr x20, [sp, #16]
    ldp x29, x30, [sp], #32
    ret

// w0 = expected kind -> sets COMP_ERR = -1 if missing, returns 0 ok / -1 err
.Lexpect:
    stp x29, x30, [sp, #-16]!
    mov x29, sp
    bl .Lmatch
    cbnz w0, 1f
    mov x0, #-1
    str x0, [x19, #COMP_ERR]
    mov w0, #-1
    ldp x29, x30, [sp], #16
    ret
1:
    mov w0, #0
    ldp x29, x30, [sp], #16
    ret

.Lskip_semis:
    stp x29, x30, [sp, #-16]!
    mov x29, sp
1:
    mov w0, #TOK_SEMI
    bl .Lmatch
    cbnz w0, 1b
    ldp x29, x30, [sp], #16
    ret

// w0 = tok_eq_cstr(x0_tok, x1_cstr, w2_len) -> 1 eq, 0 ne
.Ltok_eq:
    ldr w3, [x0, #TOK_LEN_OFF]
    cmp w3, w2
    b.ne 1f
    stp x29, x30, [sp, #-16]!
    mov x29, sp
    ldr x0, [x0, #TOK_PTR_OFF]
    mov w2, w2
    uxtw x2, w2
    bl _memcmp
    cmp w0, #0
    cset w0, eq
    ldp x29, x30, [sp], #16
    ret
1:
    mov w0, #0
    ret

// Returns current word offset in active region in x0
.Lcur_word:
    ldr x1, [x19, #COMP_IS_FN]
    cbnz x1, 1f
    ldr x0, [x19, #COMP_MAIN_LEN]
    ret
1:
    ldr x0, [x19, #COMP_FN_LEN]
    ret

// Emit 32-bit ARM64 instruction w0 into active code cursor
.Lemit:
    ldr x1, [x19, #COMP_IS_FN]
    cbnz x1, 1f
    ldr x2, [x19, #COMP_MAIN_LEN]
    cmp x2, #FN_REGION_START_WORD
    b.hs .Lemit_oom
    ldr x3, [x19, #COMP_CODE]
    str w0, [x3, x2, lsl #2]
    add x2, x2, #1
    str x2, [x19, #COMP_MAIN_LEN]
    ret
1:
    ldr x2, [x19, #COMP_FN_LEN]
    cmp x2, #MAX_CODE_WORDS
    b.hs .Lemit_oom
    ldr x3, [x19, #COMP_CODE]
    str w0, [x3, x2, lsl #2]
    add x2, x2, #1
    str x2, [x19, #COMP_FN_LEN]
    ret
.Lemit_oom:
    mov x0, #-1
    str x0, [x19, #COMP_ERR]
    ret

// Get last emitted instruction word in w0 (0 if empty)
.Llast_insn:
    ldr x1, [x19, #COMP_IS_FN]
    cbnz x1, 1f
    ldr x2, [x19, #COMP_MAIN_LEN]
    cbz x2, 2f
    sub x2, x2, #1
    ldr x3, [x19, #COMP_CODE]
    ldr w0, [x3, x2, lsl #2]
    ret
1:
    ldr x2, [x19, #COMP_FN_LEN]
    cmp x2, #FN_REGION_START_WORD
    b.ls 2f
    sub x2, x2, #1
    ldr x3, [x19, #COMP_CODE]
    ldr w0, [x3, x2, lsl #2]
    ret
2:
    mov w0, #0
    ret

// Rewind 1 emitted instruction word
.Lunemit_one:
    ldr x1, [x19, #COMP_IS_FN]
    cbnz x1, 1f
    ldr x2, [x19, #COMP_MAIN_LEN]
    cbz x2, 2f
    sub x2, x2, #1
    str x2, [x19, #COMP_MAIN_LEN]
    ret
1:
    ldr x2, [x19, #COMP_FN_LEN]
    cmp x2, #FN_REGION_START_WORD
    b.ls 2f
    sub x2, x2, #1
    str x2, [x19, #COMP_FN_LEN]
2:
    ret

// Patch word x0_word_off with branch delta to x1_target_word; w2_kind: 0=B, 1=imm19(cbz/b.cond), 2=BL, 3=ADR
.Lpatch_word:
    ldr x3, [x19, #COMP_CODE]
    ldr w4, [x3, x0, lsl #2]
    sub x5, x1, x0              // word delta
    cbz w2, .Lpw_b
    cmp w2, #1
    b.eq .Lpw_imm19
    cmp w2, #2
    b.eq .Lpw_bl
    // w2 == 3: ADR byte delta = delta * 4
    lsl x5, x5, #2
    and x6, x5, #3              // immlo
    lsl x6, x6, #29
    asr x7, x5, #2
    mov x8, #0x7FFFF
    and x7, x7, x8
    lsl x7, x7, #5
    movz w8, #0x001F
    and w4, w4, w8              // keep rd
    movz w8, #0x1000, lsl #16
    orr w4, w4, w8
    orr w4, w4, w6
    orr w4, w4, w7
    str w4, [x3, x0, lsl #2]
    ret
.Lpw_b:
    movz w6, #0x03FF, lsl #16
    movk w6, #0xFFFF
    and w5, w5, w6
    movz w7, #0x1400, lsl #16
    orr w4, w7, w5
    str w4, [x3, x0, lsl #2]
    ret
.Lpw_bl:
    movz w6, #0x03FF, lsl #16
    movk w6, #0xFFFF
    and w5, w5, w6
    movz w7, #0x9400, lsl #16
    orr w4, w7, w5
    str w4, [x3, x0, lsl #2]
    ret
.Lpw_imm19:
    mov x6, #0x7FFFF
    and x5, x5, x6
    lsl x5, x5, #5
    movz w7, #0xFF00, lsl #16
    movk w7, #0x001F
    and w4, w4, w7
    orr w4, w4, w5
    str w4, [x3, x0, lsl #2]
    ret

// Add FnReloc(x0_patch_word, x1_spec_idx, w2_kind)
.Ladd_reloc:
    ldr x3, [x19, #COMP_NRELOCS]
    cmp x3, #MAX_RELOCS
    b.hs 1f
    movz x4, #COMP_RELOCS_OFF
    add x4, x19, x4
    lsl x5, x3, #5
    add x4, x4, x5
    str x0, [x4, #RELOC_PATCH_OFF]
    str x1, [x4, #RELOC_SPEC_OFF]
    str w2, [x4, #RELOC_KIND_OFF]
    add x3, x3, #1
    str x3, [x19, #COMP_NRELOCS]
1:
    ret

// Emit mov xd (w0=reg 0..30), x1 = 64-bit imm
.Lemit_mov64:
    stp x29, x30, [sp, #-48]!
    mov x29, sp
    stp x20, x21, [sp, #16]
    str x22, [sp, #32]
    mov w20, w0
    mov x21, x1

    // If fits unsigned 16-bit (or is 0)
    lsr x2, x21, #16
    cbnz x2, 1f
    movz w0, #0xD280, lsl #16
    and x3, x21, #0xFFFF
    orr w0, w0, w3, lsl #5
    orr w0, w0, w20
    bl .Lemit
    b .Lmov64_done
1:
    // If negative fits movn (-1..-65536)
    mvn x2, x21
    lsr x3, x2, #16
    cbnz x3, 2f
    movz w0, #0x9280, lsl #16
    and x4, x2, #0xFFFF
    orr w0, w0, w4, lsl #5
    orr w0, w0, w20
    bl .Lemit
    b .Lmov64_done
2:
    // movz hw=0
    movz w0, #0xD280, lsl #16
    and x3, x21, #0xFFFF
    orr w0, w0, w3, lsl #5
    orr w0, w0, w20
    bl .Lemit

    // hw=1..3 non-zero chunks
    mov w22, #16
3:
    lsr x3, x21, x22
    and x3, x3, #0xFFFF
    cbz x3, 4f
    movz w0, #0xF280, lsl #16
    lsr w4, w22, #4
    lsl w4, w4, #21
    orr w0, w0, w4
    orr w0, w0, w3, lsl #5
    orr w0, w0, w20
    bl .Lemit
4:
    add w22, w22, #16
    cmp w22, #64
    b.lo 3b
.Lmov64_done:
    ldr x22, [sp, #32]
    ldp x20, x21, [sp, #16]
    ldp x29, x30, [sp], #48
    ret

// Emit call to absolute runtime address in x0 via x16
.Lemit_call_abs:
    stp x29, x30, [sp, #-16]!
    mov x29, sp
    mov x1, x0
    mov w0, #16
    bl .Lemit_mov64
    // blr x16 = 0xD63F0200
    movz w0, #0xD63F, lsl #16
    movk w0, #0x0200
    bl .Lemit
    ldp x29, x30, [sp], #16
    ret

// Emit local load: w0=slot, w1=ty (TY_FLOAT loads d0, else x0)
.Lemit_load_local:
    stp x29, x30, [sp, #-32]!
    mov x29, sp
    stp x20, x21, [sp, #16]
    mov w20, w0
    mov w21, w1
    add w2, w20, #1
    lsl w2, w2, #3              // off = (slot+1)*8
    cmp w20, #30
    b.hi .Lll_far
    // ldur [x29, #-off]: imm9 = (-off) & 0x1FF
    neg w3, w2
    and w3, w3, #0x1FF
    cmp w21, #TY_FLOAT
    b.eq 10f
    // ldur x0, [x29, #simm9] = 0xF84003A0 | (imm9 << 12)
    movz w0, #0xF840, lsl #16
    movk w0, #0x03A0
    orr w0, w0, w3, lsl #12
    bl .Lemit
    b 2f
10:
    // ldur d0, [x29, #simm9] = 0xFC4003A0 | (imm9 << 12)
    movz w0, #0xFC40, lsl #16
    movk w0, #0x03A0
    orr w0, w0, w3, lsl #12
    bl .Lemit
    b 2f
.Lll_far:
    // sub x9, x29, #((slot+1)*8)
    movz w0, #0xD100, lsl #16
    movk w0, #0x03A9
    orr w0, w0, w2, lsl #10
    bl .Lemit
    cmp w21, #TY_FLOAT
    b.eq 1f
    // ldr x0, [x9] = 0xF9400120
    movz w0, #0xF940, lsl #16
    movk w0, #0x0120
    bl .Lemit
    b 2f
1:
    // ldr d0, [x9] = 0xFD400120
    movz w0, #0xFD40, lsl #16
    movk w0, #0x0120
    bl .Lemit
2:
    ldp x20, x21, [sp, #16]
    ldp x29, x30, [sp], #32
    ret

// Emit local store from x0 or d0: w0=slot, w1=ty
.Lemit_store_local:
    stp x29, x30, [sp, #-32]!
    mov x29, sp
    stp x20, x21, [sp, #16]
    mov w20, w0
    mov w21, w1
    add w2, w20, #1
    lsl w2, w2, #3
    cmp w20, #30
    b.hi .Lsl_far
    neg w3, w2
    and w3, w3, #0x1FF
    cmp w21, #TY_FLOAT
    b.eq 10f
    // stur x0, [x29, #simm9] = 0xF80003A0 | (imm9 << 12)
    movz w0, #0xF800, lsl #16
    movk w0, #0x03A0
    orr w0, w0, w3, lsl #12
    bl .Lemit
    b 2f
10:
    // stur d0, [x29, #simm9] = 0xFC0003A0 | (imm9 << 12)
    movz w0, #0xFC00, lsl #16
    movk w0, #0x03A0
    orr w0, w0, w3, lsl #12
    bl .Lemit
    b 2f
.Lsl_far:
    movz w0, #0xD100, lsl #16
    movk w0, #0x03A9
    orr w0, w0, w2, lsl #10
    bl .Lemit
    cmp w21, #TY_FLOAT
    b.eq 1f
    // str x0, [x9] = 0xF9000120
    movz w0, #0xF900, lsl #16
    movk w0, #0x0120
    bl .Lemit
    b 2f
1:
    // str d0, [x9] = 0xFD000120
    movz w0, #0xFD00, lsl #16
    movk w0, #0x0120
    bl .Lemit
2:
    ldp x20, x21, [sp, #16]
    ldp x29, x30, [sp], #32
    ret

// Emit stack push: w0 = ty (TY_FLOAT pushes d0, else x0)
.Lemit_push:
    cmp w0, #TY_FLOAT
    b.eq 1f
    // str x0, [sp, #-16]! = 0xF81F0FE0
    movz w0, #0xF81F, lsl #16
    movk w0, #0x0FE0
    b .Lemit
1:
    // str d0, [sp, #-16]! = 0xFC1F0FE0
    movz w0, #0xFC1F, lsl #16
    movk w0, #0x0FE0
    b .Lemit

// Shared base JIT prologue: stp x29,x30; stp x19,x20; mov x29,sp
.Lemit_base_prologue:
    stp x29, x30, [sp, #-16]!
    mov x29, sp
    movz w0, #0xA9BF, lsl #16
    movk w0, #0x7BFD
    bl .Lemit
    movz w0, #0xA9BF, lsl #16
    movk w0, #0x53F3
    bl .Lemit
    movz w0, #0x9100, lsl #16
    movk w0, #0x03FD
    bl .Lemit
    ldp x29, x30, [sp], #16
    ret

// Shared base JIT epilogue: mov sp,x29; ldp x19,x20; ldp x29,x30; ret
.Lemit_base_epilogue:
    stp x29, x30, [sp, #-16]!
    mov x29, sp
    movz w0, #0x9100, lsl #16
    movk w0, #0x03BF
    bl .Lemit
    movz w0, #0xA8C1, lsl #16
    movk w0, #0x53F3
    bl .Lemit
    movz w0, #0xA8C1, lsl #16
    movk w0, #0x7BFD
    bl .Lemit
    movz w0, #0xD65F, lsl #16
    movk w0, #0x03C0
    bl .Lemit
    ldp x29, x30, [sp], #16
    ret

// =========================================================================
// Symbol Table: Locals, Captures, FnDef, FnSpec
// =========================================================================

// Find token x0_tok in locals array (x1_arr, x2_count), searching top-down
// Returns x0 = LocalEntry* or 0
.Lfind_local_in:
    stp x29, x30, [sp, #-48]!
    mov x29, sp
    stp x20, x21, [sp, #16]
    stp x22, x23, [sp, #32]
    mov x20, x0                 // tok
    mov x21, x2                 // i = count
    mov x22, x1                 // arr
1:
    cbz x21, 3f
    sub x21, x21, #1
    lsl x3, x21, #5
    add x23, x22, x3
    ldr x4, [x23, #LOC_HASH_OFF]
    ldr x5, [x20, #TOK_VAL_OFF]
    cmp x4, x5
    b.ne 1b
    ldr w4, [x23, #LOC_LEN_OFF]
    ldr w5, [x20, #TOK_LEN_OFF]
    cmp w4, w5
    b.ne 1b
    ldr x0, [x23, #LOC_PTR_OFF]
    ldr x1, [x20, #TOK_PTR_OFF]
    uxtw x2, w4
    bl _memcmp
    cbnz w0, 1b
    mov x0, x23
    b 4f
3:
    mov x0, #0
4:
    ldp x22, x23, [sp, #32]
    ldp x20, x21, [sp, #16]
    ldp x29, x30, [sp], #48
    ret

// Add or update local in current scope: x0_tok (can be NULL for anonymous), w1_ty -> returns w0 = slot
.Ladd_local:
    stp x29, x30, [sp, #-32]!
    mov x29, sp
    stp x20, x21, [sp, #16]
    mov x20, x0
    mov w21, w1
    cbz x20, 1f
    ldr x1, [x19, #COMP_SCOPE_PTR]
    ldr x2, [x19, #COMP_SCOPE_N]
    mov x0, x20
    bl .Lfind_local_in
    cbz x0, 1f
    str w21, [x0, #LOC_TY_OFF]
    ldr w0, [x0, #LOC_SLOT_OFF]
    b 2f
1:
    ldr x2, [x19, #COMP_SCOPE_N]
    cmp x2, #MAX_LOCALS
    b.hs 3f
    ldr x1, [x19, #COMP_SCOPE_PTR]
    lsl x3, x2, #5
    add x1, x1, x3
    cbz x20, .Lal_anon
    ldr x4, [x20, #TOK_VAL_OFF]
    ldr x5, [x20, #TOK_PTR_OFF]
    ldr w6, [x20, #TOK_LEN_OFF]
    b .Lal_fill
.Lal_anon:
    mov x4, #0
    mov x5, #0
    mov w6, #0
.Lal_fill:
    str x4, [x1, #LOC_HASH_OFF]
    str x5, [x1, #LOC_PTR_OFF]
    str w6, [x1, #LOC_LEN_OFF]
    str w21, [x1, #LOC_TY_OFF]
    str w2, [x1, #LOC_SLOT_OFF]
    add x3, x2, #1
    str x3, [x19, #COMP_SCOPE_N]
    mov w0, w2
2:
    ldp x20, x21, [sp, #16]
    ldp x29, x30, [sp], #32
    ret
3:
    mov x0, #-1
    str x0, [x19, #COMP_ERR]
    mov w0, #0
    b 2b

// Resolve local x0_tok for read (local OR parent capture):
// Returns w0 = slot_or_cap_idx, w1 = ty, w2 = is_capture (0=local, 1=cap), or w1 = -1 if missing
.Lresolve_local:
    stp x29, x30, [sp, #-32]!
    mov x29, sp
    stp x20, x21, [sp, #16]
    mov x20, x0
    ldr x1, [x19, #COMP_SCOPE_PTR]
    ldr x2, [x19, #COMP_SCOPE_N]
    bl .Lfind_local_in
    cbz x0, 1f
    ldr w1, [x0, #LOC_TY_OFF]
    ldr w0, [x0, #LOC_SLOT_OFF]
    mov w2, #0
    ldp x20, x21, [sp, #16]
    ldp x29, x30, [sp], #32
    ret
1:
    // Try parent scope capture
    ldr x1, [x19, #COMP_PARENT_PTR]
    cbz x1, .Lres_miss
    ldr x2, [x19, #COMP_PARENT_N]
    mov x0, x20
    bl .Lfind_local_in
    cbz x0, .Lres_miss
    ldr w3, [x0, #LOC_SLOT_OFF]       // parent slot
    ldr w4, [x0, #LOC_TY_OFF]         // parent ty
    // Search COMP_CAP_PTR for existing capture with parent slot w3
    ldr x5, [x19, #COMP_CAP_PTR]
    ldr x6, [x19, #COMP_CAP_N]
    mov x7, #0
2:
    cmp x7, x6
    b.hs 3f
    lsl x8, x7, #4                    // CapEntry = 16B: [0]=parent_slot(u32), [4]=ty(u32), [8]=cap_slot(u32)
    ldr w9, [x5, x8]
    cmp w9, w3
    b.ne 4f
    mov w0, w7
    mov w1, w4
    mov w2, #1
    ldp x20, x21, [sp, #16]
    ldp x29, x30, [sp], #32
    ret
4:
    add x7, x7, #1
    b 2b
3:
    cmp x6, #32
    b.hs .Lres_miss
    lsl x8, x6, #4
    add x9, x5, x8
    str w3, [x9, #0]
    str w4, [x9, #4]
    str w6, [x9, #8]
    add x7, x6, #1
    str x7, [x19, #COMP_CAP_N]
    mov w0, w6
    mov w1, w4
    mov w2, #1
    ldp x20, x21, [sp, #16]
    ldp x29, x30, [sp], #32
    ret
.Lres_miss:
    mov w0, #0
    mov w1, #-1
    mov w2, #0
    ldp x20, x21, [sp, #16]
    ldp x29, x30, [sp], #32
    ret

// Find FnDef by tok x0_tok -> returns x0 = fn_idx or -1
.Lfind_fn:
    stp x29, x30, [sp, #-48]!
    mov x29, sp
    stp x20, x21, [sp, #16]
    stp x22, x23, [sp, #32]
    mov x20, x0
    ldr x21, [x19, #COMP_NFNS]
    mov x22, #0
1:
    cmp x22, x21
    b.hs 3f
    add x3, x19, #COMP_FNS_OFF
    lsl x4, x22, #6
    add x23, x3, x4
    ldr x4, [x23, #FNDEF_HASH_OFF]
    ldr x5, [x20, #TOK_VAL_OFF]
    cmp x4, x5
    b.ne 2f
    ldr w4, [x23, #FNDEF_LEN_OFF]
    ldr w5, [x20, #TOK_LEN_OFF]
    cmp w4, w5
    b.ne 2f
    ldr x0, [x23, #FNDEF_PTR_OFF]
    ldr x1, [x20, #TOK_PTR_OFF]
    uxtw x2, w4
    bl _memcmp
    cbnz w0, 2f
    mov x0, x22
    b 4f
2:
    add x22, x22, #1
    b 1b
3:
    mov x0, #-1
4:
    ldp x22, x23, [sp, #32]
    ldp x20, x21, [sp, #16]
    ldp x29, x30, [sp], #48
    ret

// Skip balanced { ... } starting at cur pos (if at '{', advances past matching '}')
.Lskip_brace_block:
    stp x29, x30, [sp, #-32]!
    mov x29, sp
    str x20, [sp, #16]
    bl .Lpeek_kind
    cmp w0, #TOK_LBRACE
    b.ne 9f
    bl .Ladvance
    mov w20, #1
1:
    cbz w20, 9f
    bl .Lpeek_kind
    cbz w0, 9f
    cmp w0, #TOK_LBRACE
    b.ne 2f
    add w20, w20, #1
    b 3f
2:
    cmp w0, #TOK_RBRACE
    b.ne 3f
    sub w20, w20, #1
3:
    bl .Ladvance
    b 1b
9:
    ldr x20, [sp, #16]
    ldp x29, x30, [sp], #32
    ret

// Skip balanced ( ... ) starting at cur pos
.Lskip_paren_block:
    stp x29, x30, [sp, #-32]!
    mov x29, sp
    str x20, [sp, #16]
    bl .Lpeek_kind
    cmp w0, #TOK_LPAREN
    b.ne 9f
    bl .Ladvance
    mov w20, #1
1:
    cbz w20, 9f
    bl .Lpeek_kind
    cbz w0, 9f
    cmp w0, #TOK_LPAREN
    b.ne 2f
    add w20, w20, #1
    b 3f
2:
    cmp w0, #TOK_RPAREN
    b.ne 3f
    sub w20, w20, #1
3:
    bl .Ladvance
    b 1b
9:
    ldr x20, [sp, #16]
    ldp x29, x30, [sp], #32
    ret

// Pre-scan all top-level fn / async fn definitions (does NOT compile bodies yet)
.Lprescan_fns:
    stp x29, x30, [sp, #-32]!
    mov x29, sp
    stp x20, x21, [sp, #16]
    str xzr, [x19, #COMP_POS]
1:
    bl .Lpeek_kind
    cbz w0, .Lps_done
    cmp w0, #TOK_LBRACE
    b.ne 2f
    bl .Lskip_brace_block
    b 1b
2:
    mov w20, #0                 // is_async
    cmp w0, #TOK_KW_ASYNC
    b.ne 3f
    bl .Lpeek_next_kind
    cmp w0, #TOK_KW_FN
    b.ne 4f
    mov w20, #1
    bl .Ladvance
    b .Lps_fn
3:
    cmp w0, #TOK_KW_FN
    b.eq .Lps_fn
4:
    bl .Ladvance
    b 1b
.Lps_fn:
    bl .Ladvance                // consume 'fn'
    bl .Lpeek_kind
    cmp w0, #TOK_IDENT
    b.ne 1b
    bl .Lcur_tok                // fn name tok
    mov x21, x0
    ldr x2, [x19, #COMP_NFNS]
    cmp x2, #MAX_FNS
    b.hs .Lps_done
    add x3, x19, #COMP_FNS_OFF
    lsl x4, x2, #6
    add x3, x3, x4
    ldr x4, [x21, #TOK_VAL_OFF]
    ldr x5, [x21, #TOK_PTR_OFF]
    ldr w6, [x21, #TOK_LEN_OFF]
    str x4, [x3, #FNDEF_HASH_OFF]
    str x5, [x3, #FNDEF_PTR_OFF]
    str w6, [x3, #FNDEF_LEN_OFF]
    str w20, [x3, #FNDEF_ASYNC_OFF]
    ldr x7, [x19, #COMP_POS]
    str x7, [x3, #FNDEF_TOK_OFF] // index of name token
    add x2, x2, #1
    str x2, [x19, #COMP_NFNS]

    bl .Ladvance                // name
    bl .Lskip_paren_block       // (params)
    bl .Lpeek_kind
    cmp w0, #TOK_ARROW          // optional -> type
    b.ne 5f
    bl .Ladvance
    bl .Ladvance
5:
    bl .Lskip_brace_block       // { body }
    b 1b
.Lps_done:
    str xzr, [x19, #COMP_POS]
    ldp x20, x21, [sp, #16]
    ldp x29, x30, [sp], #32
    ret

// Heuristic scan inside function body tokens from cur pos: returns w0 = 1 if TOK_FLOAT or float/sqrt present
.Lfn_hint_float:
    stp x29, x30, [sp, #-32]!
    mov x29, sp
    stp x20, x21, [sp, #16]
    ldr x20, [x19, #COMP_POS]
    mov w21, #0
1:
    bl .Lpeek_kind
    cbz w0, 8f
    cmp w0, #TOK_LBRACE
    b.eq 2f
    bl .Ladvance
    b 1b
2:
    bl .Ladvance
    mov w21, #1                 // brace depth
3:
    cbz w21, 8f
    bl .Lpeek_kind
    cbz w0, 8f
    cmp w0, #TOK_LBRACE
    b.ne 4f
    add w21, w21, #1
    b 7f
4:
    cmp w0, #TOK_RBRACE
    b.ne 5f
    sub w21, w21, #1
    b 7f
5:
    cmp w0, #TOK_FLOAT
    b.ne 7f
    str x20, [x19, #COMP_POS]
    mov w0, #1
    ldp x20, x21, [sp, #16]
    ldp x29, x30, [sp], #32
    ret
7:
    bl .Ladvance
    b 3b
8:
    str x20, [x19, #COMP_POS]
    mov w0, #0
    ldp x20, x21, [sp, #16]
    ldp x29, x30, [sp], #32
    ret

// Find or compile FnSpec(w0_fn_idx, w1_arg_mask) -> returns x0 = spec_idx, w1 = ret_ty
// Frame saves caller compiler state cleanly on stack (~2600 bytes)
.Lget_or_compile_spec:
    stp x29, x30, [sp, #-16]!
    mov x29, sp
    // Search existing specs first
    ldr x2, [x19, #COMP_NSPECS]
    mov x3, #0
1:
    cmp x3, x2
    b.hs 2f
    movz x4, #COMP_SPECS_OFF
    add x4, x19, x4
    lsl x5, x3, #5
    add x4, x4, x5
    ldr w6, [x4, #FNSPEC_FN_OFF]
    cmp w6, w0
    b.ne 3f
    ldr w7, [x4, #FNSPEC_MASK_OFF]
    cmp w7, w1
    b.ne 3f
    mov x0, x3
    ldr x1, [x4, #FNSPEC_RET_TY_OFF]
    ldp x29, x30, [sp], #16
    ret
3:
    add x3, x3, #1
    b 1b

2:
    // Allocate stack frame: saved_regs+state[0..255], locals[256..2303], ret_patches[2304..2559] = 2560B
    sub sp, sp, #2560
    stp x20, x21, [sp, #0]
    stp x22, x23, [sp, #16]
    stp x24, x25, [sp, #32]
    stp x26, x27, [sp, #48]

    mov w20, w0                 // fn_idx
    mov w21, w1                 // arg_mask

    ldr x22, [x19, #COMP_NSPECS]
    cmp x22, #MAX_SPECS
    b.hs .Lgcs_err

    // Save RushComp compiler state into [sp, #64..160]
    ldr x2, [x19, #COMP_POS]
    ldr x3, [x19, #COMP_IS_FN]
    stp x2, x3, [sp, #64]
    ldr x2, [x19, #COMP_SCOPE_PTR]
    ldr x3, [x19, #COMP_SCOPE_N]
    stp x2, x3, [sp, #80]
    ldr x2, [x19, #COMP_PARENT_PTR]
    ldr x3, [x19, #COMP_PARENT_N]
    stp x2, x3, [sp, #96]
    ldr x2, [x19, #COMP_FN_RET_TY]
    ldr x3, [x19, #COMP_FN_RET_PATCH_PTR]
    stp x2, x3, [sp, #112]
    ldr x2, [x19, #COMP_FN_RET_NPATCH]
    ldr x3, [x19, #COMP_LOOP_PATCH_PTR]
    stp x2, x3, [sp, #128]
    ldr x2, [x19, #COMP_LOOP_NPATCH]
    str x2, [sp, #144]

    // Setup FnDef pointer
    add x2, x19, #COMP_FNS_OFF
    lsl x3, x20, #6
    add x23, x2, x3             // FnDef*

    // Initialize FnSpec slot before compiling body (enables recursion!)
    movz x2, #COMP_SPECS_OFF
    add x2, x19, x2
    lsl x3, x22, #5
    add x24, x2, x3             // FnSpec*
    str w20, [x24, #FNSPEC_FN_OFF]
    str w21, [x24, #FNSPEC_MASK_OFF]
    ldr x25, [x19, #COMP_FN_LEN]
    str x25, [x24, #FNSPEC_CODE_OFF]
    add x2, x22, #1
    str x2, [x19, #COMP_NSPECS]

    // Jump pos to FnDef tok_idx
    ldr x2, [x23, #FNDEF_TOK_OFF]
    str x2, [x19, #COMP_POS]
    mov x2, #1
    str x2, [x19, #COMP_IS_FN]

    // Tentative return type
    mov w0, w21
    cbnz w0, .Lgcs_tent_flt
    bl .Lfn_hint_float
    cbnz w0, .Lgcs_tent_flt
    mov x2, #TY_INT
    b .Lgcs_set_tent
.Lgcs_tent_flt:
    mov x2, #TY_FLOAT
.Lgcs_set_tent:
    str x2, [x24, #FNSPEC_RET_TY_OFF]
    str x2, [x19, #COMP_FN_RET_TY]

    // New empty scope on stack [sp, #256..2303] and ret_patches at [sp, #2304..2559]
    add x2, sp, #256
    str x2, [x19, #COMP_SCOPE_PTR]
    str xzr, [x19, #COMP_SCOPE_N]
    str xzr, [x19, #COMP_PARENT_PTR]
    str xzr, [x19, #COMP_PARENT_N]
    add x2, sp, #2304
    str x2, [x19, #COMP_FN_RET_PATCH_PTR]
    str xzr, [x19, #COMP_FN_RET_NPATCH]
    str xzr, [x19, #COMP_LOOP_PATCH_PTR]
    str xzr, [x19, #COMP_LOOP_NPATCH]

    // Advance past fn name and '('
    bl .Ladvance
    mov w0, #TOK_LPAREN
    bl .Lexpect

    // Emit function prologue:
    bl .Lemit_base_prologue
    // Record sub sp placeholder offset in x26
    bl .Lcur_word
    mov x26, x0
    // sub sp, sp, #16 = 0xD10043FF
    movz w0, #0xD100, lsl #16
    movk w0, #0x43FF
    bl .Lemit

    // Parse params (x0..x7) and store into local slots 0..7
    mov w27, #0                 // param idx
.Lgcs_param_loop:
    bl .Lpeek_kind
    cmp w0, #TOK_RPAREN
    b.eq .Lgcs_params_done
    cmp w0, #TOK_IDENT
    b.ne .Lgcs_params_done
    bl .Lcur_tok
    // Determine param ty from arg_mask bit w27
    lsr w1, w21, w27
    and w1, w1, #1              // TY_INT(0) or TY_FLOAT(1)
    bl .Ladd_local              // w0 = slot
    mov w25, w0
    // Optional ': type' annotation
    bl .Ladvance
    mov w0, #TOK_COLON
    bl .Lmatch
    cbz w0, 4f
    bl .Lpeek_kind
    cmp w0, #TOK_IDENT
    b.ne 4f
    bl .Lcur_tok
    adrp x1, .Ls_float@PAGE
    add x1, x1, .Ls_float@PAGEOFF
    mov w2, #5
    bl .Ltok_eq
    cbz w0, 5f
    mov w1, #TY_FLOAT
    ldr x2, [x19, #COMP_SCOPE_PTR]
    lsl x3, x25, #5
    add x3, x2, x3
    str w1, [x3, #LOC_TY_OFF]
5:
    bl .Ladvance
4:
    // Emit store param register x_{w27} into slot w25 (single stur for slot <= 30)
    add w2, w25, #1
    lsl w2, w2, #3
    cmp w25, #30
    b.hi .Lgcs_pstore_far
    neg w3, w2
    and w3, w3, #0x1FF
    movz w0, #0xF800, lsl #16
    movk w0, #0x03A0
    orr w0, w0, w3, lsl #12
    orr w0, w0, w27
    bl .Lemit
    b .Lgcs_pstore_done
.Lgcs_pstore_far:
    movz w0, #0xD100, lsl #16
    movk w0, #0x03A9
    orr w0, w0, w2, lsl #10
    bl .Lemit
    // str x_{w27}, [x9] = 0xF9000120 | w27
    movz w0, #0xF900, lsl #16
    movk w0, #0x0120
    orr w0, w0, w27
    bl .Lemit
.Lgcs_pstore_done:

    add w27, w27, #1
    mov w0, #TOK_COMMA
    bl .Lmatch
    b .Lgcs_param_loop

.Lgcs_params_done:
    mov w0, #TOK_RPAREN
    bl .Lexpect
    // Optional '-> type'
    mov w0, #TOK_ARROW
    bl .Lmatch
    cbz w0, 6f
    bl .Ladvance
6:
    str w27, [x23, #FNDEF_NPARAMS_OFF]

    // Expect '{' and compile block body
    bl .Lparse_block            // w0 = tail expr ty (or TY_INT)
    mov w27, w0                 // tail_ty

    // If implicit tail is float while no explicit return, or explicit return set COMP_FN_RET_TY:
    ldr x1, [x19, #COMP_FN_RET_NPATCH]
    cbnz x1, 7f
    mov w1, w27
    uxtw x1, w1
    str x1, [x19, #COMP_FN_RET_TY]
7:
    // Fn epilogue target (BEFORE fmov x0, d0 so explicit returns also populate x0!)
    bl .Lcur_word
    mov x25, x0
    // Patch all return branches to x25
    ldr x2, [x19, #COMP_FN_RET_PATCH_PTR]
    ldr x3, [x19, #COMP_FN_RET_NPATCH]
    mov x4, #0
9:
    cmp x4, x3
    b.hs 10f
    ldr x0, [x2, x4, lsl #3]
    mov x1, x25
    stp x2, x3, [sp, #-32]!
    str x4, [sp, #16]
    mov w2, #0                  // B
    bl .Lpatch_word
    ldr x4, [sp, #16]
    ldp x2, x3, [sp], #32
    add x4, x4, #1
    b 9b
10:
    // If return type is TY_FLOAT, ensure x0 also holds f64 bits (fmov x0, d0 = 0x9E660000)
    ldr x1, [x19, #COMP_FN_RET_TY]
    cmp x1, #TY_FLOAT
    b.ne 8f
    movz w0, #0x9E66, lsl #16
    bl .Lemit
8:
    // Emit epilogue: mov sp, x29; ldp x19, x20, [sp], #16; ldp x29, x30, [sp], #16; ret
    bl .Lemit_base_epilogue

    // Patch prologue frame size: ((nlocals * 8 + 15) & ~15), min 16
    ldr x1, [x19, #COMP_SCOPE_N]
    lsl x1, x1, #3
    add x1, x1, #15
    and x1, x1, #~15
    cmp x1, #16
    b.hs 11f
    mov x1, #16
11:
    movz w0, #0xD100, lsl #16
    movk w0, #0x03FF
    orr w0, w0, w1, lsl #10
    ldr x2, [x19, #COMP_CODE]
    str w0, [x2, x26, lsl #2]

    // Record final ret_ty & code_end on FnSpec
    ldr x27, [x19, #COMP_FN_RET_TY]
    str x27, [x24, #FNSPEC_RET_TY_OFF]
    bl .Lcur_word
    str x0, [x24, #FNSPEC_END_OFF]

    // Restore caller RushComp state
    ldp x2, x3, [sp, #64]
    str x2, [x19, #COMP_POS]
    str x3, [x19, #COMP_IS_FN]
    ldp x2, x3, [sp, #80]
    str x2, [x19, #COMP_SCOPE_PTR]
    str x3, [x19, #COMP_SCOPE_N]
    ldp x2, x3, [sp, #96]
    str x2, [x19, #COMP_PARENT_PTR]
    str x3, [x19, #COMP_PARENT_N]
    ldp x2, x3, [sp, #112]
    str x2, [x19, #COMP_FN_RET_TY]
    str x3, [x19, #COMP_FN_RET_PATCH_PTR]
    ldp x2, x3, [sp, #128]
    str x2, [x19, #COMP_FN_RET_NPATCH]
    str x3, [x19, #COMP_LOOP_PATCH_PTR]
    ldr x2, [sp, #144]
    str x2, [x19, #COMP_LOOP_NPATCH]

    mov x0, x22                 // spec_idx
    mov x1, x27                 // ret_ty
    ldp x20, x21, [sp, #0]
    ldp x22, x23, [sp, #16]
    ldp x24, x25, [sp, #32]
    ldp x26, x27, [sp, #48]
    add sp, sp, #2560
    ldp x29, x30, [sp], #16
    ret

.Lgcs_err:
    mov x0, #-1
    str x0, [x19, #COMP_ERR]
    mov x0, #0
    mov x1, #TY_INT
    ldp x20, x21, [sp, #0]
    ldp x22, x23, [sp, #16]
    ldp x24, x25, [sp, #32]
    ldp x26, x27, [sp, #48]
    add sp, sp, #2560
    ldp x29, x30, [sp], #16
    ret

// =========================================================================
// Helper to ensure x0 or d0 conversion
// =========================================================================
// Ensure current top value is float d0 if cur_ty==TY_INT -> emits scvtf d0, x0
.Lcoerce_d0:
    cmp w0, #TY_FLOAT
    b.eq 1f
    stp x29, x30, [sp, #-16]!
    mov x29, sp
    movz w0, #0x9E62, lsl #16
    bl .Lemit
    ldp x29, x30, [sp], #16
1:
    ret

// Ensure x0 holds value as bool/int (if TY_FLOAT -> fcmp d0, #0.0; cset x0, ne)
.Lcoerce_bool_x0:
    cmp w0, #TY_FLOAT
    b.eq 1f
    ret
1:
    stp x29, x30, [sp, #-16]!
    mov x29, sp
    // fcmp d0, #0.0 = 0x1E602008
    movz w0, #0x1E60, lsl #16
    movk w0, #0x2008
    bl .Lemit
    // cset x0, ne = 0x9A9F07E0
    movz w0, #0x9A9F, lsl #16
    movk w0, #0x07E0
    bl .Lemit
    ldp x29, x30, [sp], #16
    ret

// =========================================================================
// Compiler: Primary, Pipe, Unary, Mul, Add, Cmp, Eq, And, Or, Assign
// =========================================================================

// .Lparse_primary -> returns w0 = ty, w1 = 0
.Lparse_primary:
    stp x29, x30, [sp, #-96]!
    mov x29, sp
    stp x20, x21, [sp, #16]
    stp x22, x23, [sp, #32]
    stp x24, x25, [sp, #48]
    stp x26, x27, [sp, #64]
    str x28, [sp, #80]

    bl .Lpeek_kind
    cmp w0, #TOK_INT
    b.ne 1f
    bl .Lcur_tok
    ldr x20, [x0, #TOK_VAL_OFF]
    bl .Ladvance
    mov w0, #0                  // x0
    mov x1, x20
    bl .Lemit_mov64
    mov w0, #TY_INT
    mov w1, #0
    b .Lp_done
1:
    cmp w0, #TOK_FLOAT
    b.ne 2f
    bl .Lcur_tok
    ldr x20, [x0, #TOK_VAL_OFF] // ieee754 bits
    bl .Ladvance
    mov w0, #0
    mov x1, x20
    bl .Lemit_mov64
    // fmov d0, x0 = 0x9E670000
    movz w0, #0x9E67, lsl #16
    bl .Lemit
    mov w0, #TY_FLOAT
    mov w1, #0
    b .Lp_done
2:
    cmp w0, #TOK_KW_TRUE
    b.ne 3f
    bl .Ladvance
    mov w0, #0
    mov x1, #1
    bl .Lemit_mov64
    mov w0, #TY_INT
    mov w1, #0
    b .Lp_done
3:
    cmp w0, #TOK_KW_FALSE
    b.ne 4f
    bl .Ladvance
    mov w0, #0
    mov x1, #0
    bl .Lemit_mov64
    mov w0, #TY_INT
    mov w1, #0
    b .Lp_done
4:
    cmp w0, #TOK_LPAREN
    b.ne 5f
    bl .Ladvance
    bl .Lparse_expr
    mov w20, w0
    mov w0, #TOK_RPAREN
    bl .Lexpect
    mov w0, w20
    mov w1, #0
    b .Lp_done
5:
    cmp w0, #TOK_LBRACE
    b.ne 6f
    bl .Lparse_block
    mov w1, #0
    b .Lp_done
6:
    cmp w0, #TOK_KW_SPAWN
    b.ne 7f
    bl .Lparse_spawn
    mov w1, #0
    b .Lp_done
7:
    cmp w0, #TOK_KW_IF
    b.ne 8f
    bl .Lparse_if
    mov w1, #0
    b .Lp_done
8:
    cmp w0, #TOK_IDENT
    b.eq .Lp_ident

    mov x0, #-1
    str x0, [x19, #COMP_ERR]
    mov w0, #TY_INT
    mov w1, #0
    b .Lp_done

.Lp_ident:
    bl .Lcur_tok
    mov x20, x0                 // ident token
    bl .Lpeek_next_kind
    cmp w0, #TOK_LPAREN
    b.eq .Lp_call

    // Variable reference
    bl .Ladvance
    mov x0, x20
    bl .Lresolve_local
    cmp w1, #-1
    b.eq .Lp_undef
    mov w21, w0                 // slot or cap_idx
    mov w22, w1                 // ty
    cbnz w2, .Lp_cap_load
    mov w0, w21
    mov w1, w22
    bl .Lemit_load_local
    mov w0, w22
    mov w1, #0
    b .Lp_done
.Lp_cap_load:
    cmp w22, #TY_FLOAT
    b.eq 1f
    // ldr x0, [x20, #(cap_idx*8)] = 0xF9400280 | (cap_idx << 10)
    movz w0, #0xF940, lsl #16
    movk w0, #0x0280
    orr w0, w0, w21, lsl #10
    bl .Lemit
    mov w0, w22
    mov w1, #0
    b .Lp_done
1:
    // ldr d0, [x20, #(cap_idx*8)] = 0xFD400280 | (cap_idx << 10)
    movz w0, #0xFD40, lsl #16
    movk w0, #0x0280
    orr w0, w0, w21, lsl #10
    bl .Lemit
    mov w0, w22
    mov w1, #0
    b .Lp_done

.Lp_undef:
    mov x0, #-1
    str x0, [x19, #COMP_ERR]
    mov w0, #TY_INT
    mov w1, #0
    b .Lp_done

.Lp_call:
    bl .Ladvance                // consume name
    bl .Ladvance                // consume '('

    // Check builtins first:
    mov x0, x20
    adrp x1, .Ls_range_iter@PAGE
    add x1, x1, .Ls_range_iter@PAGEOFF
    mov w2, #10
    bl .Ltok_eq
    cbz w0, 1f
    bl .Lparse_pipeline_after_range
    mov w1, #0
    b .Lp_done
1:
    mov x0, x20
    adrp x1, .Ls_par_for@PAGE
    add x1, x1, .Ls_par_for@PAGEOFF
    mov w2, #7
    bl .Ltok_eq
    cbz w0, 2f
    bl .Lparse_par_for
    mov w1, #0
    b .Lp_done
2:
    mov x0, x20
    adrp x1, .Ls_chan@PAGE
    add x1, x1, .Ls_chan@PAGEOFF
    mov w2, #4
    bl .Ltok_eq
    cbz w0, 3f
    // chan(cap?)
    bl .Lpeek_kind
    cmp w0, #TOK_RPAREN
    b.ne 21f
    mov w0, #0
    mov x1, #16
    bl .Lemit_mov64
    b 22f
21:
    bl .Lparse_expr
22:
    mov w0, #TOK_RPAREN
    bl .Lexpect
    adrp x0, _rush_chan_create@GOTPAGE
    ldr x0, [x0, _rush_chan_create@GOTPAGEOFF]
    bl .Lemit_call_abs
    mov w0, #TY_CHAN
    mov w1, #0
    b .Lp_done
3:
    mov x0, x20
    adrp x1, .Ls_send@PAGE
    add x1, x1, .Ls_send@PAGEOFF
    mov w2, #4
    bl .Ltok_eq
    cbz w0, 4f
    // send(ch, val)
    bl .Lparse_expr
    mov w0, #TY_INT
    bl .Lemit_push
    mov w0, #TOK_COMMA
    bl .Lexpect
    bl .Lparse_expr
    cmp w0, #TY_FLOAT
    b.ne 31f
    // fmov x1, d0 = 0x9E660001
    movz w0, #0x9E66, lsl #16
    movk w0, #0x0001
    bl .Lemit
    b 32f
31:
    // mov x1, x0 = 0xAA0003E1
    movz w0, #0xAA00, lsl #16
    movk w0, #0x03E1
    bl .Lemit
32:
    mov w0, #TOK_RPAREN
    bl .Lexpect
    // ldr x0, [sp], #16 = 0xF84107E0
    movz w0, #0xF841, lsl #16
    movk w0, #0x07E0
    bl .Lemit
    adrp x0, _rush_chan_send@GOTPAGE
    ldr x0, [x0, _rush_chan_send@GOTPAGEOFF]
    bl .Lemit_call_abs
    mov w0, #TY_INT
    mov w1, #0
    b .Lp_done
4:
    mov x0, x20
    adrp x1, .Ls_recv@PAGE
    add x1, x1, .Ls_recv@PAGEOFF
    mov w2, #4
    bl .Ltok_eq
    cbz w0, 5f
    // recv(ch) -> blocking recv returning val
    bl .Lparse_expr
    mov w0, #TOK_RPAREN
    bl .Lexpect
    // sub sp, sp, #16 = 0xD10043FF; zero slot so closed recv returns 0
    movz w0, #0xD100, lsl #16
    movk w0, #0x43FF
    bl .Lemit
    // str xzr, [sp] = 0xF90003FF
    movz w0, #0xF900, lsl #16
    movk w0, #0x03FF
    bl .Lemit
    // mov x1, sp = 0x910003E1
    movz w0, #0x9100, lsl #16
    movk w0, #0x03E1
    bl .Lemit
    // mov x2, #1 = 0xD2800022
    movz w0, #0xD280, lsl #16
    movk w0, #0x0022
    bl .Lemit
    adrp x0, _rush_chan_recv@GOTPAGE
    ldr x0, [x0, _rush_chan_recv@GOTPAGEOFF]
    bl .Lemit_call_abs
    // ldr x0, [sp], #16 = 0xF84107E0
    movz w0, #0xF841, lsl #16
    movk w0, #0x07E0
    bl .Lemit
    mov w0, #TY_INT
    mov w1, #0
    b .Lp_done
5:
    mov x0, x20
    adrp x1, .Ls_try_recv@PAGE
    add x1, x1, .Ls_try_recv@PAGEOFF
    mov w2, #8
    bl .Ltok_eq
    cbz w0, 6f
    bl .Lparse_expr
    mov w0, #TOK_RPAREN
    bl .Lexpect
    movz w0, #0xD100, lsl #16
    movk w0, #0x43FF
    bl .Lemit
    movz w0, #0x9100, lsl #16
    movk w0, #0x03E1
    bl .Lemit
    // mov x2, #0 = 0xD2800002
    movz w0, #0xD280, lsl #16
    movk w0, #0x0002
    bl .Lemit
    adrp x0, _rush_chan_recv@GOTPAGE
    ldr x0, [x0, _rush_chan_recv@GOTPAGEOFF]
    bl .Lemit_call_abs
    // cmp x0, #0; ldr x9, [sp], #16; csinv x0, x9, xzr, ne -> returns -1 if empty
    movz w0, #0xF100, lsl #16
    movk w0, #0x001F
    bl .Lemit
    movz w0, #0xF841, lsl #16
    movk w0, #0x07E9
    bl .Lemit
    // csinv x0, x9, xzr, ne = 0xDA9F1120
    movz w0, #0xDA9F, lsl #16
    movk w0, #0x1120
    bl .Lemit
    mov w0, #TY_INT
    mov w1, #0
    b .Lp_done
6:
    mov x0, x20
    adrp x1, .Ls_close@PAGE
    add x1, x1, .Ls_close@PAGEOFF
    mov w2, #5
    bl .Ltok_eq
    cbz w0, 7f
    bl .Lparse_expr
    mov w0, #TOK_RPAREN
    bl .Lexpect
    adrp x0, _rush_chan_close@GOTPAGE
    ldr x0, [x0, _rush_chan_close@GOTPAGEOFF]
    bl .Lemit_call_abs
    mov w0, #0
    mov x1, #0
    bl .Lemit_mov64
    mov w0, #TY_INT
    mov w1, #0
    b .Lp_done
7:
    mov x0, x20
    adrp x1, .Ls_num_threads@PAGE
    add x1, x1, .Ls_num_threads@PAGEOFF
    mov w2, #11
    bl .Ltok_eq
    cbz w0, 8f
    mov w0, #TOK_RPAREN
    bl .Lexpect
    adrp x0, _rush_num_threads@GOTPAGE
    ldr x0, [x0, _rush_num_threads@GOTPAGEOFF]
    bl .Lemit_call_abs
    // uxtw x0, w0 = 0xD3407C00 (or ubfm x0, x0, #0, #31 = 0xD3407C00)
    movz w0, #0xD340, lsl #16
    movk w0, #0x7C00
    bl .Lemit
    mov w0, #TY_INT
    mov w1, #0
    b .Lp_done
8:
    mov x0, x20
    adrp x1, .Ls_task_race@PAGE
    add x1, x1, .Ls_task_race@PAGEOFF
    mov w2, #9
    bl .Ltok_eq
    cbz w0, 9f
    bl .Lparse_task_race
    mov w1, #0
    b .Lp_done
9:
    mov x0, x20
    adrp x1, .Ls_task_all@PAGE
    add x1, x1, .Ls_task_all@PAGEOFF
    mov w2, #8
    bl .Ltok_eq
    cbz w0, 10f
    bl .Lparse_task_all
    mov w1, #0
    b .Lp_done
10:
    mov x0, x20
    adrp x1, .Ls_int@PAGE
    add x1, x1, .Ls_int@PAGEOFF
    mov w2, #3
    bl .Ltok_eq
    cbz w0, 11f
    bl .Lparse_expr
    mov w21, w0
    mov w0, #TOK_RPAREN
    bl .Lexpect
    cmp w21, #TY_FLOAT
    b.ne 101f
    // fcvtzs x0, d0 = 0x9E780000
    movz w0, #0x9E78, lsl #16
    bl .Lemit
101:
    mov w0, #TY_INT
    mov w1, #0
    b .Lp_done
11:
    mov x0, x20
    adrp x1, .Ls_float@PAGE
    add x1, x1, .Ls_float@PAGEOFF
    mov w2, #5
    bl .Ltok_eq
    cbz w0, 12f
    bl .Lparse_expr
    mov w21, w0
    mov w0, #TOK_RPAREN
    bl .Lexpect
    mov w0, w21
    bl .Lcoerce_d0
    mov w0, #TY_FLOAT
    mov w1, #0
    b .Lp_done
12:
    mov x0, x20
    adrp x1, .Ls_sqrt@PAGE
    add x1, x1, .Ls_sqrt@PAGEOFF
    mov w2, #4
    bl .Ltok_eq
    cbz w0, 13f
    bl .Lparse_expr
    mov w21, w0
    mov w0, #TOK_RPAREN
    bl .Lexpect
    mov w0, w21
    bl .Lcoerce_d0
    // fsqrt d0, d0 = 0x1E61C000
    movz w0, #0x1E61, lsl #16
    movk w0, #0xC000
    bl .Lemit
    mov w0, #TY_FLOAT
    mov w1, #0
    b .Lp_done
13:
    mov x0, x20
    adrp x1, .Ls_abs@PAGE
    add x1, x1, .Ls_abs@PAGEOFF
    mov w2, #3
    bl .Ltok_eq
    cbz w0, .Lp_user_call
    bl .Lparse_expr
    mov w21, w0
    mov w0, #TOK_RPAREN
    bl .Lexpect
    cmp w21, #TY_FLOAT
    b.ne 131f
    // fabs d0, d0 = 0x1E60C000
    movz w0, #0x1E60, lsl #16
    movk w0, #0xC000
    bl .Lemit
    mov w0, #TY_FLOAT
    mov w1, #0
    b .Lp_done
131:
    // cmp x0, #0; cneg x0, x0, lt (csneg x0, x0, x0, ge = 0xDA80A400)
    movz w0, #0xF100, lsl #16
    movk w0, #0x001F
    bl .Lemit
    movz w0, #0xDA80, lsl #16
    movk w0, #0xA400
    bl .Lemit
    mov w0, #TY_INT
    mov w1, #0
    b .Lp_done

.Lp_user_call:
    mov x0, x20
    bl .Lfind_fn
    cmp x0, #-1
    b.eq .Lp_undef
    mov w21, w0                 // fn_idx
    mov w22, #0                 // arg_count
    mov w23, #0                 // arg_mask
.Lp_uc_args:
    bl .Lpeek_kind
    cmp w0, #TOK_RPAREN
    b.eq .Lp_uc_args_done
    bl .Lparse_expr
    mov w24, w0                 // arg_ty
    cmp w24, #TY_FLOAT
    b.ne 1f
    mov w2, #1
    lsl w2, w2, w22
    orr w23, w23, w2
1:
    // 1-argument fast-path: keep arg0 directly in x0 (skip stack spill + pop)
    cbnz w22, .Lp_uc_push_arg
    bl .Lpeek_kind
    cmp w0, #TOK_RPAREN
    b.ne .Lp_uc_push_arg
    bl .Ladvance                // consume ')'
    mov w22, #1
    cmp w24, #TY_FLOAT
    b.ne .Lp_uc_call
    movz w0, #0x9E66, lsl #16   // fmov x0, d0
    bl .Lemit
    b .Lp_uc_call

.Lp_uc_push_arg:
    mov w0, w24
    bl .Lemit_push
    add w22, w22, #1
    mov w0, #TOK_COMMA
    bl .Lmatch
    cbnz w0, .Lp_uc_args
.Lp_uc_args_done:
    mov w0, #TOK_RPAREN
    bl .Lexpect

    // Pop pushed args in reverse order into x0..x_{argc-1} (ldr x_i, [sp], #16 = 0xF84107E0 | i)
    mov w24, w22
.Lp_uc_pop:
    cbz w24, .Lp_uc_call
    sub w24, w24, #1
    movz w0, #0xF841, lsl #16
    movk w0, #0x07E0
    orr w0, w0, w24
    bl .Lemit
    b .Lp_uc_pop

.Lp_uc_call:
    mov w0, w21
    mov w1, w23
    bl .Lget_or_compile_spec    // x0=spec_idx, w1=ret_ty
    mov x24, x0
    mov w25, w1

    // Check if FnDef is async
    add x2, x19, #COMP_FNS_OFF
    lsl x3, x21, #6
    ldr w26, [x2, x3, lsl #0]   // load async separately below
    add x2, x2, x3
    ldr w26, [x2, #FNDEF_ASYNC_OFF]
    cbnz w26, .Lp_uc_async

    // Synchronous call: bl 0 + reloc
    bl .Lcur_word
    mov x1, x24
    mov w2, #RELOC_BL
    bl .Ladd_reloc
    movz w0, #0x9400, lsl #16
    bl .Lemit
    // Note: if ret_ty == TY_FLOAT, JIT fn already returned value in d0 AND x0!
    mov w0, w25
    mov w1, #0
    b .Lp_done

.Lp_uc_async:
    // async fn called directly without spawn: spawns on task pool and returns TY_TASK_*
    // Move x0..x3 -> x2..x5, x0 = x19, x1 = adr fn
    // mov x5, x3; mov x4, x2; mov x3, x1; mov x2, x0
    movz w0, #0xAA03, lsl #16
    movk w0, #0x03E5
    bl .Lemit
    movz w0, #0xAA02, lsl #16
    movk w0, #0x03E4
    bl .Lemit
    movz w0, #0xAA01, lsl #16
    movk w0, #0x03E3
    bl .Lemit
    movz w0, #0xAA00, lsl #16
    movk w0, #0x03E2
    bl .Lemit
    // mov x0, x19 = 0xAA1303E0
    movz w0, #0xAA13, lsl #16
    movk w0, #0x03E0
    bl .Lemit
    bl .Lcur_word
    mov x1, x24
    mov w2, #RELOC_ADR_X1
    bl .Ladd_reloc
    // adr x1, 0 = 0x10000001
    movz w0, #0x1000, lsl #16
    movk w0, #0x0001
    bl .Lemit
    adrp x0, _rush_jit_spawn@GOTPAGE
    ldr x0, [x0, _rush_jit_spawn@GOTPAGEOFF]
    bl .Lemit_call_abs
    cmp w25, #TY_FLOAT
    b.eq 1f
    mov w0, #TY_TASK_INT
    mov w1, #0
    b .Lp_done
1:
    mov w0, #TY_TASK_FLOAT
    mov w1, #0

.Lp_done:
    ldr x28, [sp, #80]
    ldp x26, x27, [sp, #64]
    ldp x24, x25, [sp, #48]
    ldp x22, x23, [sp, #32]
    ldp x20, x21, [sp, #16]
    ldp x29, x30, [sp], #96
    ret

// =========================================================================
// task_race(t0, t1, ...) & task_all(t0, t1, ...)
// =========================================================================
.Lparse_task_race:
    stp x29, x30, [sp, #-48]!
    mov x29, sp
    stp x20, x21, [sp, #16]
    str x22, [sp, #32]
    mov w20, #0                 // count
    mov w21, #TY_INT
1:
    bl .Lpeek_kind
    cmp w0, #TOK_RPAREN
    b.eq 2f
    bl .Lparse_expr
    cmp w0, #TY_TASK_FLOAT
    b.ne 3f
    mov w21, #TY_FLOAT
3:
    // push task ptr onto stack
    mov w0, #TY_INT
    bl .Lemit_push
    add w20, w20, #1
    mov w0, #TOK_COMMA
    bl .Lmatch
    cbnz w0, 1b
2:
    mov w0, #TOK_RPAREN
    bl .Lexpect
    // Compact 16B stack slots into contiguous 8B pointer array at [sp]
    mov w22, #1
10:
    cmp w22, w20
    b.hs 11f
    // ldr x9, [sp, #(i*16)] ; str x9, [sp, #(i*8)]
    lsl w3, w22, #1
    movz w0, #0xF940, lsl #16
    movk w0, #0x03E9
    orr w0, w0, w3, lsl #10
    bl .Lemit
    movz w0, #0xF900, lsl #16
    movk w0, #0x03E9
    orr w0, w0, w22, lsl #10
    bl .Lemit
    add w22, w22, #1
    b 10b
11:
    // mov x0, sp = 0x910003E0
    movz w0, #0x9100, lsl #16
    movk w0, #0x03E0
    bl .Lemit
    mov w0, #1
    uxtw x1, w20
    bl .Lemit_mov64
    adrp x0, _rush_task_race@GOTPAGE
    ldr x0, [x0, _rush_task_race@GOTPAGEOFF]
    bl .Lemit_call_abs
    // Pop stack args: add sp, sp, #(count*16)
    lsl w2, w20, #4
    cbz w2, 4f
    movz w0, #0x9100, lsl #16
    movk w0, #0x03FF
    orr w0, w0, w2, lsl #10
    bl .Lemit
4:
    cmp w21, #TY_FLOAT
    b.ne 5f
    movz w0, #0x9E67, lsl #16   // fmov d0, x0
    bl .Lemit
5:
    mov w0, w21
    ldr x22, [sp, #32]
    ldp x20, x21, [sp, #16]
    ldp x29, x30, [sp], #48
    ret

.Lparse_task_all:
    stp x29, x30, [sp, #-48]!
    mov x29, sp
    stp x20, x21, [sp, #16]
    str x22, [sp, #32]
    mov w20, #0
1:
    bl .Lpeek_kind
    cmp w0, #TOK_RPAREN
    b.eq 2f
    bl .Lparse_expr
    mov w0, #TY_INT
    bl .Lemit_push
    add w20, w20, #1
    mov w0, #TOK_COMMA
    bl .Lmatch
    cbnz w0, 1b
2:
    mov w0, #TOK_RPAREN
    bl .Lexpect
    mov w22, #1
10:
    cmp w22, w20
    b.hs 11f
    lsl w3, w22, #1
    movz w0, #0xF940, lsl #16
    movk w0, #0x03E9
    orr w0, w0, w3, lsl #10
    bl .Lemit
    movz w0, #0xF900, lsl #16
    movk w0, #0x03E9
    orr w0, w0, w22, lsl #10
    bl .Lemit
    add w22, w22, #1
    b 10b
11:
    movz w0, #0x9100, lsl #16
    movk w0, #0x03E0            // x0 = sp
    bl .Lemit
    mov w0, #1
    uxtw x1, w20
    bl .Lemit_mov64
    movz w0, #0xD280, lsl #16
    movk w0, #0x0002            // x2 = NULL (no out buf needed)
    bl .Lemit
    adrp x0, _rush_task_all@GOTPAGE
    ldr x0, [x0, _rush_task_all@GOTPAGEOFF]
    bl .Lemit_call_abs
    lsl w2, w20, #4
    cbz w2, 4f
    movz w0, #0x9100, lsl #16
    movk w0, #0x03FF
    orr w0, w0, w2, lsl #10
    bl .Lemit
4:
    movz w0, #0xD280, lsl #16   // mov x0, #0
    bl .Lemit
    mov w0, #TY_INT
    ldr x22, [sp, #32]
    ldp x20, x21, [sp, #16]
    ldp x29, x30, [sp], #48
    ret

// =========================================================================
// spawn fn(...) or spawn { ... }
// =========================================================================
.Lparse_spawn:
    stp x29, x30, [sp, #-64]!
    mov x29, sp
    stp x20, x21, [sp, #16]
    stp x22, x23, [sp, #32]
    stp x24, x25, [sp, #48]

    bl .Ladvance                // consume 'spawn'
    bl .Lpeek_kind
    cmp w0, #TOK_LBRACE
    b.eq .Lspawn_block

    // Check if IDENT '(' (direct fn spawn)
    cmp w0, #TOK_IDENT
    b.ne .Lspawn_err
    bl .Lpeek_next_kind
    cmp w0, #TOK_LPAREN
    b.ne .Lspawn_err

    bl .Lcur_tok
    mov x20, x0
    bl .Lfind_fn
    cmp x0, #-1
    b.eq .Lspawn_err
    mov w21, w0                 // fn_idx
    bl .Ladvance                // name
    bl .Ladvance                // '('

    mov w22, #0                 // argc (<= 4)
    mov w23, #0                 // arg_mask
1:
    bl .Lpeek_kind
    cmp w0, #TOK_RPAREN
    b.eq 2f
    bl .Lparse_expr
    cmp w0, #TY_FLOAT
    b.ne 3f
    mov w2, #1
    lsl w2, w2, w22
    orr w23, w23, w2
3:
    bl .Lemit_push
    add w22, w22, #1
    mov w0, #TOK_COMMA
    bl .Lmatch
    cbnz w0, 1b
2:
    mov w0, #TOK_RPAREN
    bl .Lexpect

    // Zero unused arg regs x2..x5 (or first pop args into x2..x5)
    mov w24, #4
4:
    cmp w24, w22
    b.ls 5f
    sub w24, w24, #1
    // mov x_{w24+2}, #0 = 0xD2800000 | (w24+2)
    add w2, w24, #2
    movz w0, #0xD280, lsl #16
    orr w0, w0, w2
    bl .Lemit
    b 4b
5:
    mov w24, w22
6:
    cbz w24, 7f
    sub w24, w24, #1
    // ldr x_{w24+2}, [sp], #16 = 0xF84107E0 | (w24+2)
    add w2, w24, #2
    movz w0, #0xF841, lsl #16
    movk w0, #0x07E0
    orr w0, w0, w2
    bl .Lemit
    b 6b
7:
    mov w0, w21
    mov w1, w23
    bl .Lget_or_compile_spec    // x0=spec_idx, w1=ret_ty
    mov x24, x0
    mov w25, w1

    // mov x0, x19 = 0xAA1303E0
    movz w0, #0xAA13, lsl #16
    movk w0, #0x03E0
    bl .Lemit
    bl .Lcur_word
    mov x1, x24
    mov w2, #RELOC_ADR_X1
    bl .Ladd_reloc
    // adr x1, 0 = 0x10000001
    movz w0, #0x1000, lsl #16
    movk w0, #0x0001
    bl .Lemit
    adrp x0, _rush_jit_spawn@GOTPAGE
    ldr x0, [x0, _rush_jit_spawn@GOTPAGEOFF]
    bl .Lemit_call_abs
    cmp w25, #TY_FLOAT
    b.eq 8f
    mov w0, #TY_TASK_INT
    b .Lspawn_done
8:
    mov w0, #TY_TASK_FLOAT
    b .Lspawn_done

.Lspawn_block:
    // Compile anonymous block thunk receiving up to 4 captured parent locals in x0..x3
    // [0..127]=saved_state, [128..2175]=locals, [2176..2687]=caps
    sub sp, sp, #2816
    ldr x2, [x19, #COMP_IS_FN]
    ldr x3, [x19, #COMP_SCOPE_PTR]
    stp x2, x3, [sp, #0]
    ldr x2, [x19, #COMP_SCOPE_N]
    ldr x3, [x19, #COMP_PARENT_PTR]
    stp x2, x3, [sp, #16]
    ldr x2, [x19, #COMP_PARENT_N]
    ldr x3, [x19, #COMP_CAP_PTR]
    stp x2, x3, [sp, #32]
    ldr x2, [x19, #COMP_CAP_N]
    ldr x3, [x19, #COMP_FN_RET_TY]
    stp x2, x3, [sp, #48]
    ldr x2, [x19, #COMP_FN_RET_PATCH_PTR]
    ldr x3, [x19, #COMP_FN_RET_NPATCH]
    stp x2, x3, [sp, #64]
    ldr x2, [x19, #COMP_LOOP_PATCH_PTR]
    ldr x3, [x19, #COMP_LOOP_NPATCH]
    stp x2, x3, [sp, #80]

    // Set parent = old scope, new scope = [sp, #128..2175], cap = [sp, #2176..2687]
    ldr x2, [sp, #8]          // old scope ptr
    ldr x3, [sp, #16]         // old scope n
    str x2, [x19, #COMP_PARENT_PTR]
    str x3, [x19, #COMP_PARENT_N]
    add x2, sp, #128
    str x2, [x19, #COMP_SCOPE_PTR]
    str xzr, [x19, #COMP_SCOPE_N]
    add x2, sp, #2176
    str x2, [x19, #COMP_CAP_PTR]
    str xzr, [x19, #COMP_CAP_N]
    str xzr, [x19, #COMP_FN_RET_PATCH_PTR]
    str xzr, [x19, #COMP_FN_RET_NPATCH]
    str xzr, [x19, #COMP_LOOP_PATCH_PTR]
    str xzr, [x19, #COMP_LOOP_NPATCH]
    mov x2, #1
    str x2, [x19, #COMP_IS_FN]

    // Allocate FnSpec for thunk so ADR reloc patches automatically!
    ldr x22, [x19, #COMP_NSPECS]
    movz x2, #COMP_SPECS_OFF
    add x2, x19, x2
    lsl x3, x22, #5
    add x23, x2, x3
    mov w2, #-1
    str w2, [x23, #FNSPEC_FN_OFF]
    str wzr, [x23, #FNSPEC_MASK_OFF]
    ldr x2, [x19, #COMP_FN_LEN]
    str x2, [x23, #FNSPEC_CODE_OFF]
    add x2, x22, #1
    str x2, [x19, #COMP_NSPECS]

    // Emit thunk prologue:
    bl .Lemit_base_prologue
    // sub sp, sp, #32; stp x0, x1, [sp, #0]; stp x2, x3, [sp, #16]; mov x20, sp
    movz w0, #0xD100, lsl #16
    movk w0, #0x83FF
    bl .Lemit
    movz w0, #0xA900, lsl #16
    movk w0, #0x07E0
    bl .Lemit
    movz w0, #0xA901, lsl #16
    movk w0, #0x0FE2
    bl .Lemit
    movz w0, #0x9100, lsl #16
    movk w0, #0x03F4
    bl .Lemit

    bl .Lcur_word
    mov x24, x0                 // sub sp, sp, #16 placeholder
    movz w0, #0xD100, lsl #16
    movk w0, #0x43FF
    bl .Lemit

    bl .Lparse_block
    mov w25, w0                 // tail_ty
    cmp w25, #TY_FLOAT
    b.ne 1f
    movz w0, #0x9E66, lsl #16   // fmov x0, d0
    bl .Lemit
1:
    // Epilogue
    bl .Lemit_base_epilogue

    // Patch thunk frame size
    ldr x1, [x19, #COMP_SCOPE_N]
    lsl x1, x1, #3
    add x1, x1, #15
    and x1, x1, #~15
    cmp x1, #16
    b.hs 2f
    mov x1, #16
2:
    movz w0, #0xD100, lsl #16
    movk w0, #0x03FF
    orr w0, w0, w1, lsl #10
    ldr x2, [x19, #COMP_CODE]
    str w0, [x2, x24, lsl #2]

    // Remember ncaps & cap_buf before restoring state
    ldr x24, [x19, #COMP_CAP_N]

    // Restore caller state (keep parent locals active!)
    ldp x2, x3, [sp, #0]
    str x2, [x19, #COMP_IS_FN]
    str x3, [x19, #COMP_SCOPE_PTR]
    ldp x2, x3, [sp, #16]
    str x2, [x19, #COMP_SCOPE_N]
    str x3, [x19, #COMP_PARENT_PTR]
    ldp x2, x3, [sp, #32]
    str x2, [x19, #COMP_PARENT_N]
    str x3, [x19, #COMP_CAP_PTR]
    ldp x2, x3, [sp, #48]
    str x2, [x19, #COMP_CAP_N]
    str x3, [x19, #COMP_FN_RET_TY]
    ldp x2, x3, [sp, #64]
    str x2, [x19, #COMP_FN_RET_PATCH_PTR]
    str x3, [x19, #COMP_FN_RET_NPATCH]
    ldp x2, x3, [sp, #80]
    str x2, [x19, #COMP_LOOP_PATCH_PTR]
    str x3, [x19, #COMP_LOOP_NPATCH]

    // In caller: load captured parent locals into x2..x5 (max 4)
    cmp x24, #4
    b.ls 3f
    mov x24, #4
3:
    mov w20, #0
4:
    cmp x20, x24
    b.hs 5f
    add x2, sp, #2176
    lsl x3, x20, #4
    ldr w4, [x2, x3]            // parent_slot
    // sub x9, x29, #((parent_slot+1)*8)
    add w5, w4, #1
    lsl w5, w5, #3
    movz w0, #0xD100, lsl #16
    movk w0, #0x03A9
    orr w0, w0, w5, lsl #10
    bl .Lemit
    // ldr x_{w20+2}, [x9] = 0xF9400120 | (w20+2)
    add w5, w20, #2
    movz w0, #0xF940, lsl #16
    movk w0, #0x0120
    orr w0, w0, w5
    bl .Lemit
    add x20, x20, #1
    b 4b
5:
    // Zero remaining x_{k+2} up to x5
    cmp x20, #4
    b.hs 6f
    add w5, w20, #2
    movz w0, #0xD280, lsl #16
    orr w0, w0, w5
    bl .Lemit
    add x20, x20, #1
    b 5b
6:
    // mov x0, x19 = 0xAA1303E0
    movz w0, #0xAA13, lsl #16
    movk w0, #0x03E0
    bl .Lemit
    bl .Lcur_word
    mov x1, x22
    mov w2, #RELOC_ADR_X1
    bl .Ladd_reloc
    movz w0, #0x1000, lsl #16
    movk w0, #0x0001
    bl .Lemit
    adrp x0, _rush_jit_spawn@GOTPAGE
    ldr x0, [x0, _rush_jit_spawn@GOTPAGEOFF]
    bl .Lemit_call_abs

    add sp, sp, #2816
    cmp w25, #TY_FLOAT
    b.eq 7f
    mov w0, #TY_TASK_INT
    b .Lspawn_done
7:
    mov w0, #TY_TASK_FLOAT
    b .Lspawn_done

.Lspawn_err:
    mov x0, #-1
    str x0, [x19, #COMP_ERR]
    mov w0, #TY_INT
.Lspawn_done:
    ldp x24, x25, [sp, #48]
    ldp x22, x23, [sp, #32]
    ldp x20, x21, [sp, #16]
    ldp x29, x30, [sp], #64
    ret

// =========================================================================
// Pipeline Compiler: range_iter(start, end) | map(...) | filter(...) | par_sum()/par_count()/sum()/count()
// =========================================================================
.Lparse_pipeline_after_range:
    stp x29, x30, [sp, #-32]!
    mov x29, sp
    stp x20, x21, [sp, #16]

    // Parse start, end and push onto stack
    bl .Lparse_expr
    mov w0, #TY_INT
    bl .Lemit_push
    mov w0, #TOK_COMMA
    bl .Lexpect
    bl .Lparse_expr
    mov w0, #TY_INT
    bl .Lemit_push
    mov w0, #TOK_RPAREN
    bl .Lexpect

    // Layout: [0..255]=saved_regs+state+skip_patches+scratch, [256..575]=stages(320B), [576..2623]=locals(2048B), [2624..3135]=caps(512B) = 3200B
    sub sp, sp, #3200
    stp x22, x23, [sp, #0]
    stp x24, x25, [sp, #16]
    stp x26, x27, [sp, #32]
    str x28, [sp, #48]

    mov x20, #0                 // nstages
    mov x21, #0                 // par_flag (0=seq, 1=par)
    mov x22, #0                 // is_count (0=sum, 1=count)

.Lpipe_stage_loop:
    mov w0, #TOK_PIPE
    bl .Lmatch
    cbz w0, .Lpipe_err

    bl .Lpeek_kind
    cmp w0, #TOK_IDENT
    b.ne .Lpipe_err
    bl .Lcur_tok
    mov x23, x0
    bl .Ladvance
    mov w0, #TOK_LPAREN
    bl .Lexpect

    // Check stage name: map, filter, par_sum, par_count, sum, count
    mov x0, x23
    adrp x1, .Ls_map@PAGE
    add x1, x1, .Ls_map@PAGEOFF
    mov w2, #3
    bl .Ltok_eq
    cbz w0, 1f
    mov w24, #1                 // STG_MAP
    b .Lpipe_capture_lambda
1:
    mov x0, x23
    adrp x1, .Ls_filter@PAGE
    add x1, x1, .Ls_filter@PAGEOFF
    mov w2, #6
    bl .Ltok_eq
    cbz w0, 2f
    mov w24, #2                 // STG_FILTER
    b .Lpipe_capture_lambda
2:
    mov x0, x23
    adrp x1, .Ls_par_sum@PAGE
    add x1, x1, .Ls_par_sum@PAGEOFF
    mov w2, #7
    bl .Ltok_eq
    cbz w0, 3f
    mov x21, #1
    mov x22, #0
    b .Lpipe_term
3:
    mov x0, x23
    adrp x1, .Ls_par_count@PAGE
    add x1, x1, .Ls_par_count@PAGEOFF
    mov w2, #9
    bl .Ltok_eq
    cbz w0, 4f
    mov x21, #1
    mov x22, #1
    b .Lpipe_term
4:
    mov x0, x23
    adrp x1, .Ls_sum@PAGE
    add x1, x1, .Ls_sum@PAGEOFF
    mov w2, #3
    bl .Ltok_eq
    cbz w0, 5f
    mov x21, #0
    mov x22, #0
    b .Lpipe_term
5:
    mov x0, x23
    adrp x1, .Ls_count@PAGE
    add x1, x1, .Ls_count@PAGEOFF
    mov w2, #5
    bl .Ltok_eq
    cbz w0, .Lpipe_err
    mov x21, #0
    mov x22, #1
    b .Lpipe_term

.Lpipe_capture_lambda:
    cmp x20, #8
    b.hs .Lpipe_err
    bl .Lcur_tok
    mov x25, x0                 // lambda param tok
    mov w0, #TOK_IDENT
    bl .Lexpect
    mov w0, #TOK_FAT_ARROW
    bl .Lexpect
    ldr x26, [x19, #COMP_POS]   // body start tok idx

    // Store Stage in [sp, #256..] (offset = x20 * STG_SIZE)
    mov x2, #STG_SIZE
    mul x2, x20, x2
    add x3, sp, #256
    add x3, x3, x2
    str x24, [x3, #STG_KIND_OFF]
    ldr x4, [x25, #TOK_PTR_OFF]
    ldr w5, [x25, #TOK_LEN_OFF]
    ldr x6, [x25, #TOK_VAL_OFF]
    str x4, [x3, #STG_PARAM_PTR_OFF]
    str x5, [x3, #STG_PARAM_LEN_OFF]
    str x6, [x3, #STG_PARAM_HASH_OFF]
    str x26, [x3, #STG_BODY_TOK_OFF]
    add x20, x20, #1

    // Skip tokens until matching ')' of map(...) / filter(...)
    mov w27, #1                 // paren depth
6:
    cbz w27, .Lpipe_stage_loop
    bl .Lpeek_kind
    cbz w0, .Lpipe_err
    cmp w0, #TOK_LPAREN
    b.ne 7f
    add w27, w27, #1
    b 8f
7:
    cmp w0, #TOK_RPAREN
    b.ne 8f
    sub w27, w27, #1
8:
    bl .Ladvance
    b 6b

.Lpipe_term:
    mov w0, #TOK_RPAREN
    bl .Lexpect

    // Save RushComp state at [sp, #64..127], skip_patches at [sp, #128..191], scratch at [sp, #192..255]
    ldr x2, [x19, #COMP_POS]
    ldr x3, [x19, #COMP_IS_FN]
    stp x2, x3, [sp, #64]
    ldr x2, [x19, #COMP_SCOPE_PTR]
    ldr x3, [x19, #COMP_SCOPE_N]
    stp x2, x3, [sp, #80]
    ldr x2, [x19, #COMP_PARENT_PTR]
    ldr x3, [x19, #COMP_PARENT_N]
    stp x2, x3, [sp, #96]
    ldr x2, [x19, #COMP_CAP_PTR]
    ldr x3, [x19, #COMP_CAP_N]
    stp x2, x3, [sp, #112]

    // Setup child scope = [sp, #576..2623], caps = [sp, #2624..3135]
    ldp x2, x3, [sp, #80]
    str x2, [x19, #COMP_PARENT_PTR]
    str x3, [x19, #COMP_PARENT_N]
    add x2, sp, #576
    str x2, [x19, #COMP_SCOPE_PTR]
    str xzr, [x19, #COMP_SCOPE_N]
    add x2, sp, #2624
    str x2, [x19, #COMP_CAP_PTR]
    str xzr, [x19, #COMP_CAP_N]
    mov x2, #1
    str x2, [x19, #COMP_IS_FN]

    // Allocate FnSpec slot for chunk_fn
    ldr x23, [x19, #COMP_NSPECS]
    movz x2, #COMP_SPECS_OFF
    add x2, x19, x2
    lsl x3, x23, #5
    add x24, x2, x3
    mov w2, #-1
    str w2, [x24, #FNSPEC_FN_OFF]
    ldr x2, [x19, #COMP_FN_LEN]
    str x2, [x24, #FNSPEC_CODE_OFF]
    add x2, x23, #1
    str x2, [x19, #COMP_NSPECS]

    // Chunk ABI: int64_t chunk_fn(void *x0_env, int64_t x1_start, int64_t x2_end)
    // Register-allocated loop: x20=env, x21=idx, x22=end, x23=acc (int), slot0=elem, slot1=float_acc
    movz w0, #0xA9BF, lsl #16
    movk w0, #0x7BFD            // stp x29, x30, [sp, #-16]!
    bl .Lemit
    movz w0, #0xA9BF, lsl #16
    movk w0, #0x53F3            // stp x19, x20, [sp, #-16]!
    bl .Lemit
    movz w0, #0xA9BF, lsl #16
    movk w0, #0x5BF5            // stp x21, x22, [sp, #-16]!
    bl .Lemit
    movz w0, #0xA9BF, lsl #16
    movk w0, #0x63F7            // stp x23, x24, [sp, #-16]!
    bl .Lemit
    movz w0, #0x9100, lsl #16
    movk w0, #0x03FD            // mov x29, sp
    bl .Lemit
    movz w0, #0xAA00, lsl #16
    movk w0, #0x03F4            // mov x20, x0 (env)
    bl .Lemit
    movz w0, #0xAA01, lsl #16
    movk w0, #0x03F5            // mov x21, x1 (idx)
    bl .Lemit
    movz w0, #0xAA02, lsl #16
    movk w0, #0x03F6            // mov x22, x2 (end)
    bl .Lemit
    movz w0, #0xD280, lsl #16
    movk w0, #0x0017            // mov x23, #0 (acc)
    bl .Lemit
    bl .Lcur_word
    mov x24, x0                 // sub sp placeholder
    movz w0, #0xD100, lsl #16
    movk w0, #0x43FF
    bl .Lemit

    // Reserve slot 0=elem, slot 1=float_acc (0.0)
    mov x0, #0
    mov w1, #TY_INT
    bl .Ladd_local              // slot 0
    mov x0, #0
    mov w1, #TY_INT
    bl .Ladd_local              // slot 1
    // Zero float_acc slot 1 once before loop: stur xzr, [x29, #-16] = 0xF81F03BF
    movz w0, #0xF81F, lsl #16
    movk w0, #0x03BF
    bl .Lemit

    // Loop top: cmp x21, x22; b.ge loop_end
    bl .Lcur_word
    mov x25, x0                 // loop_top
    movz w0, #0xEB16, lsl #16
    movk w0, #0x02BF            // cmp x21, x22
    bl .Lemit
    bl .Lcur_word
    mov x26, x0                 // b.ge loop_end
    movz w0, #0x5400, lsl #16
    movk w0, #0x000A
    bl .Lemit

    // elem (slot 0) = x21: stur x21, [x29, #-8] = 0xF81F83B5
    movz w0, #0xF81F, lsl #16
    movk w0, #0x83B5
    bl .Lemit

    mov w27, #TY_INT            // cur_ty
    mov x28, #0                 // n_filter_skips

    // Compile each stage s = 0..x20-1
    mov w0, #0
    str w0, [sp, #192]          // stage cursor
.Lpipe_compile_stage:
    ldr w0, [sp, #192]
    cmp w0, w20
    b.hs .Lpipe_accum

    mov x1, #STG_SIZE
    mul x2, x0, x1
    add x3, sp, #256
    add x2, x3, x2              // Stage*

    // Bind stage param name to slot 0 (with cur_ty = w27)
    ldr x3, [x19, #COMP_SCOPE_PTR]
    ldr x4, [x2, #STG_PARAM_HASH_OFF]
    ldr x5, [x2, #STG_PARAM_PTR_OFF]
    ldr w6, [x2, #STG_PARAM_LEN_OFF]
    str x4, [x3, #LOC_HASH_OFF]
    str x5, [x3, #LOC_PTR_OFF]
    str w6, [x3, #LOC_LEN_OFF]
    str w27, [x3, #LOC_TY_OFF]

    ldr x4, [x2, #STG_BODY_TOK_OFF]
    str x4, [x19, #COMP_POS]
    ldr x4, [x2, #STG_KIND_OFF]
    str x4, [sp, #200]

    bl .Lparse_expr             // w0 = expr_ty
    mov w3, w0
    ldr x4, [sp, #200]
    cmp x4, #1                  // STG_MAP
    b.ne .Lpipe_stg_filter

    mov w27, w3                 // update cur_ty
    mov w0, #0
    mov w1, w27
    bl .Lemit_store_local
    b .Lpipe_next_stg

.Lpipe_stg_filter:
    mov w0, w3
    bl .Lcoerce_bool_x0
    bl .Lcur_word
    add x1, sp, #128
    str x0, [x1, x28, lsl #3]
    add x28, x28, #1
    movz w0, #0xB400, lsl #16   // cbz x0, skip
    bl .Lemit

.Lpipe_next_stg:
    ldr w0, [sp, #192]
    add w0, w0, #1
    str w0, [sp, #192]
    b .Lpipe_compile_stage

.Lpipe_accum:
    cbnz x22, .Lpipe_do_count
    // SUM: acc += elem (TY_INT or TY_FLOAT)
    cmp w27, #TY_FLOAT
    b.eq .Lpipe_sum_f64
    mov w0, #0
    mov w1, #TY_INT
    bl .Lemit_load_local        // x0 = elem
    movz w0, #0x8B00, lsl #16
    movk w0, #0x02F7            // add x23, x23, x0
    bl .Lemit
    b .Lpipe_step

.Lpipe_sum_f64:
    mov w0, #1
    mov w1, #TY_FLOAT
    bl .Lemit_load_local        // d0 = float_acc
    movz w0, #0x1E60, lsl #16
    movk w0, #0x4001            // fmov d1, d0 = 0x1E604001
    bl .Lemit
    mov w0, #0
    mov w1, #TY_FLOAT
    bl .Lemit_load_local        // d0 = elem
    movz w0, #0x1E60, lsl #16
    movk w0, #0x2820            // fadd d0, d1, d0
    bl .Lemit
    mov w0, #1
    mov w1, #TY_FLOAT
    bl .Lemit_store_local
    b .Lpipe_step

.Lpipe_do_count:
    movz w0, #0x9100, lsl #16
    movk w0, #0x06F7            // add x23, x23, #1
    bl .Lemit

.Lpipe_step:
    bl .Lcur_word
    mov x1, x0                  // loop_step target
    mov x9, #0
1:
    cmp x9, x28
    b.hs 2f
    add x3, sp, #128
    ldr x0, [x3, x9, lsl #3]
    stp x1, x9, [sp, #-16]!
    mov w2, #1                  // imm19
    bl .Lpatch_word
    ldp x1, x9, [sp], #16
    add x9, x9, #1
    b 1b
2:
    // idx += 1 in register x21: add x21, x21, #1
    movz w0, #0x9100, lsl #16
    movk w0, #0x06B5
    bl .Lemit

    // b loop_top
    bl .Lcur_word
    sub x1, x25, x0
    movz w2, #0x03FF, lsl #16
    movk w2, #0xFFFF
    and w1, w1, w2
    movz w0, #0x1400, lsl #16
    orr w0, w0, w1
    bl .Lemit

    // loop_end
    bl .Lcur_word
    mov x1, x0
    mov x0, x26
    mov w2, #1                  // imm19
    bl .Lpatch_word

    // Return acc in x0 (x23 for int/count, slot 1 for float_acc)
    cbnz x22, .Lpipe_ret_reg
    cmp w27, #TY_FLOAT
    b.ne .Lpipe_ret_reg
    mov w0, #1
    mov w1, #TY_INT
    bl .Lemit_load_local
    b .Lpipe_chunk_epilogue
.Lpipe_ret_reg:
    movz w0, #0xAA17, lsl #16
    movk w0, #0x03E0            // mov x0, x23
    bl .Lemit

.Lpipe_chunk_epilogue:
    movz w0, #0x9100, lsl #16
    movk w0, #0x03BF            // mov sp, x29
    bl .Lemit
    movz w0, #0xA8C1, lsl #16
    movk w0, #0x63F7            // ldp x23, x24, [sp], #16
    bl .Lemit
    movz w0, #0xA8C1, lsl #16
    movk w0, #0x5BF5            // ldp x21, x22, [sp], #16
    bl .Lemit
    movz w0, #0xA8C1, lsl #16
    movk w0, #0x53F3            // ldp x19, x20, [sp], #16
    bl .Lemit
    movz w0, #0xA8C1, lsl #16
    movk w0, #0x7BFD            // ldp x29, x30, [sp], #16
    bl .Lemit
    movz w0, #0xD65F, lsl #16
    movk w0, #0x03C0            // ret
    bl .Lemit

    // Patch chunk frame size
    ldr x1, [x19, #COMP_SCOPE_N]
    lsl x1, x1, #3
    add x1, x1, #15
    and x1, x1, #~15
    cmp x1, #16
    b.hs 3f
    mov x1, #16
3:
    movz w0, #0xD100, lsl #16
    movk w0, #0x03FF
    orr w0, w0, w1, lsl #10
    ldr x2, [x19, #COMP_CODE]
    str w0, [x2, x24, lsl #2]

    // Save ncaps
    ldr x25, [x19, #COMP_CAP_N]

    // Restore caller state (preserve caller's pos AFTER terminal ')')
    ldp x2, x3, [sp, #64]
    str x2, [x19, #COMP_POS]
    str x3, [x19, #COMP_IS_FN]
    ldp x2, x3, [sp, #80]
    str x2, [x19, #COMP_SCOPE_PTR]
    str x3, [x19, #COMP_SCOPE_N]
    ldp x2, x3, [sp, #96]
    str x2, [x19, #COMP_PARENT_PTR]
    str x3, [x19, #COMP_PARENT_N]
    ldp x2, x3, [sp, #112]
    str x2, [x19, #COMP_CAP_PTR]
    str x3, [x19, #COMP_CAP_N]

    // In caller: pop end -> x4, start -> x3 (Wait: build env on stack if caps > 0!)
    // Emit ldr x4, [sp], #16 (end) = 0xF84107E4
    //      ldr x3, [sp], #16 (start) = 0xF84107E3
    // If ncaps > 0: allocate stack env (ncaps*8 + 15) & ~15 bytes, populate captured slots, mov x2, sp!
    // Wait: pop end & start FIRST before touching sp for env!
    movz w0, #0xF841, lsl #16
    movk w0, #0x07E4            // ldr x4, [sp], #16 (end)
    bl .Lemit
    movz w0, #0xF841, lsl #16
    movk w0, #0x07E3            // ldr x3, [sp], #16 (start)
    bl .Lemit

    mov x26, #0                 // env stack bytes to free after call
    cbz x25, .Lpipe_no_env
    lsl x26, x25, #3
    add x26, x26, #15
    and x26, x26, #~15
    // sub sp, sp, #x26
    movz w0, #0xD100, lsl #16
    movk w0, #0x03FF
    orr w0, w0, w26, lsl #10
    bl .Lemit
    mov x20, #0
4:
    cmp x20, x25
    b.hs 5f
    add x2, sp, #2624
    lsl x3, x20, #4
    ldr w4, [x2, x3]            // parent_slot
    // sub x9, x29, #((parent_slot+1)*8)
    add w5, w4, #1
    lsl w5, w5, #3
    movz w0, #0xD100, lsl #16
    movk w0, #0x03A9
    orr w0, w0, w5, lsl #10
    bl .Lemit
    // ldr x9, [x9] = 0xF9400129
    movz w0, #0xF940, lsl #16
    movk w0, #0x0129
    bl .Lemit
    // str x9, [sp, #(i*8)] = 0xF90003E9 | (i << 10)
    movz w0, #0xF900, lsl #16
    movk w0, #0x03E9
    orr w0, w0, w20, lsl #10
    bl .Lemit
    add x20, x20, #1
    b 4b
5:
    // mov x2, sp = 0x910003E2
    movz w0, #0x9100, lsl #16
    movk w0, #0x03E2
    bl .Lemit
    b .Lpipe_emit_call
.Lpipe_no_env:
    // mov x2, #0 = 0xD2800002
    movz w0, #0xD280, lsl #16
    movk w0, #0x0002
    bl .Lemit

.Lpipe_emit_call:
    cbz x21, .Lpipe_call_seq
    // Multi-core: _rush_par_range_exec(x19, adr chunk_fn, x2_env, x3_start, x4_end, x5_kind)
    // mov x0, x19 = 0xAA1303E0
    movz w0, #0xAA13, lsl #16
    movk w0, #0x03E0
    bl .Lemit
    bl .Lcur_word
    mov x1, x23
    mov w2, #RELOC_ADR_X1
    bl .Ladd_reloc
    movz w0, #0x1000, lsl #16
    movk w0, #0x0001            // adr x1, chunk
    bl .Lemit
    // Compute kind -> x5
    cbz x22, 6f
    mov w5, #PAR_KIND_COUNT
    b 7f
6:
    cmp w27, #TY_FLOAT
    mov w5, #PAR_KIND_SUM_I64
    b.ne 7f
    mov w5, #PAR_KIND_SUM_F64
7:
    movz w0, #0xD280, lsl #16
    movk w0, #0x0005
    orr w0, w0, w5, lsl #5
    bl .Lemit
    adrp x0, _rush_par_range_exec@GOTPAGE
    ldr x0, [x0, _rush_par_range_exec@GOTPAGEOFF]
    bl .Lemit_call_abs
    b .Lpipe_post_call

.Lpipe_call_seq:
    // Direct sequential call to chunk_fn(x0_env, x1_start, x2_end)
    // mov x0, x2; mov x1, x3; mov x2, x4
    movz w0, #0xAA02, lsl #16
    movk w0, #0x03E0
    bl .Lemit
    movz w0, #0xAA03, lsl #16
    movk w0, #0x03E1
    bl .Lemit
    movz w0, #0xAA04, lsl #16
    movk w0, #0x03E2
    bl .Lemit
    bl .Lcur_word
    mov x1, x23
    mov w2, #RELOC_BL
    bl .Ladd_reloc
    movz w0, #0x9400, lsl #16   // bl chunk_fn
    bl .Lemit

.Lpipe_post_call:
    cbz x26, 8f
    // add sp, sp, #x26
    movz w0, #0x9100, lsl #16
    movk w0, #0x03FF
    orr w0, w0, w26, lsl #10
    bl .Lemit
8:
    cbnz x22, .Lpipe_ret_int
    cmp w27, #TY_FLOAT
    b.ne .Lpipe_ret_int
    // fmov d0, x0 = 0x9E670000
    movz w0, #0x9E67, lsl #16
    bl .Lemit
    mov w0, #TY_FLOAT
    b .Lpipe_done
.Lpipe_ret_int:
    mov w0, #TY_INT
    b .Lpipe_done

.Lpipe_err:
    mov x0, #-1
    str x0, [x19, #COMP_ERR]
    mov w0, #TY_INT
.Lpipe_done:
    ldr x28, [sp, #48]
    ldp x26, x27, [sp, #32]
    ldp x24, x25, [sp, #16]
    ldp x22, x23, [sp, #0]
    add sp, sp, #3200
    ldp x20, x21, [sp, #16]
    ldp x29, x30, [sp], #32
    ret

// =========================================================================
// par_for(start, end, i => { ... })
// =========================================================================
.Lparse_par_for:
    stp x29, x30, [sp, #-32]!
    mov x29, sp
    stp x20, x21, [sp, #16]

    bl .Lparse_expr             // start
    mov w0, #TY_INT
    bl .Lemit_push
    mov w0, #TOK_COMMA
    bl .Lexpect
    bl .Lparse_expr             // end
    mov w0, #TY_INT
    bl .Lemit_push
    mov w0, #TOK_COMMA
    bl .Lexpect

    // [0..127]=saved_regs+state, [128..2175]=locals, [2176..2687]=caps
    sub sp, sp, #2816
    stp x22, x23, [sp, #0]
    stp x24, x25, [sp, #16]
    stp x26, x27, [sp, #32]

    bl .Lcur_tok
    mov x20, x0                 // loop var tok
    mov w0, #TOK_IDENT
    bl .Lexpect
    mov w0, #TOK_FAT_ARROW
    bl .Lexpect

    // Save state at [sp, #48..127]
    ldr x2, [x19, #COMP_IS_FN]
    ldr x3, [x19, #COMP_SCOPE_PTR]
    stp x2, x3, [sp, #48]
    ldr x2, [x19, #COMP_SCOPE_N]
    ldr x3, [x19, #COMP_PARENT_PTR]
    stp x2, x3, [sp, #64]
    ldr x2, [x19, #COMP_PARENT_N]
    ldr x3, [x19, #COMP_CAP_PTR]
    stp x2, x3, [sp, #80]
    ldr x2, [x19, #COMP_CAP_N]
    ldr x3, [x19, #COMP_LOOP_PATCH_PTR]
    stp x2, x3, [sp, #96]
    ldr x2, [x19, #COMP_LOOP_NPATCH]
    str x2, [sp, #112]

    ldr x2, [sp, #56]          // COMP_SCOPE_PTR
    ldr x3, [sp, #64]          // COMP_SCOPE_N
    str x2, [x19, #COMP_PARENT_PTR]
    str x3, [x19, #COMP_PARENT_N]
    add x2, sp, #128
    str x2, [x19, #COMP_SCOPE_PTR]
    str xzr, [x19, #COMP_SCOPE_N]
    add x2, sp, #2176
    str x2, [x19, #COMP_CAP_PTR]
    str xzr, [x19, #COMP_CAP_N]
    mov x2, #1
    str x2, [x19, #COMP_IS_FN]

    ldr x21, [x19, #COMP_NSPECS]
    movz x2, #COMP_SPECS_OFF
    add x2, x19, x2
    lsl x3, x21, #5
    add x2, x2, x3
    mov w3, #-1
    str w3, [x2, #FNSPEC_FN_OFF]
    ldr x3, [x19, #COMP_FN_LEN]
    str x3, [x2, #FNSPEC_CODE_OFF]
    add x3, x21, #1
    str x3, [x19, #COMP_NSPECS]

    // Chunk prologue
    bl .Lemit_base_prologue
    movz w0, #0xAA00, lsl #16
    movk w0, #0x03F4            // mov x20, x0 (env)
    bl .Lemit
    bl .Lcur_word
    mov x22, x0                 // sub sp placeholder
    movz w0, #0xD100, lsl #16
    movk w0, #0x43FF
    bl .Lemit

    // slot 0 = i (loop var), slot 1 = end
    mov x0, x20
    mov w1, #TY_INT
    bl .Ladd_local
    mov x0, #0
    mov w1, #TY_INT
    bl .Ladd_local

    movz w0, #0xAA01, lsl #16
    movk w0, #0x03E0
    bl .Lemit
    mov w0, #0
    mov w1, #TY_INT
    bl .Lemit_store_local
    movz w0, #0xAA02, lsl #16
    movk w0, #0x03E0
    bl .Lemit
    mov w0, #1
    mov w1, #TY_INT
    bl .Lemit_store_local

    bl .Lcur_word
    mov x23, x0                 // loop_top
    mov w0, #0
    mov w1, #TY_INT
    bl .Lemit_load_local
    movz w0, #0xD100, lsl #16
    movk w0, #0x43A9
    bl .Lemit
    movz w0, #0xF940, lsl #16
    movk w0, #0x0121
    bl .Lemit
    movz w0, #0xEB01, lsl #16
    movk w0, #0x001F
    bl .Lemit
    bl .Lcur_word
    mov x24, x0
    movz w0, #0x5400, lsl #16
    movk w0, #0x000A
    bl .Lemit

    // Body: block or expr
    bl .Lpeek_kind
    cmp w0, #TOK_LBRACE
    b.ne 1f
    bl .Lparse_block
    b 2f
1:
    bl .Lparse_expr
2:
    // i += 1
    mov w0, #0
    mov w1, #TY_INT
    bl .Lemit_load_local
    movz w0, #0x9100, lsl #16
    movk w0, #0x0400
    bl .Lemit
    mov w0, #0
    mov w1, #TY_INT
    bl .Lemit_store_local

    bl .Lcur_word
    sub x1, x23, x0
    movz w2, #0x03FF, lsl #16
    movk w2, #0xFFFF
    and w1, w1, w2
    movz w0, #0x1400, lsl #16
    orr w0, w0, w1
    bl .Lemit

    bl .Lcur_word
    mov x1, x0
    mov x0, x24
    mov w2, #1
    bl .Lpatch_word

    movz w0, #0xD280, lsl #16
    bl .Lemit
    movz w0, #0x9100, lsl #16
    movk w0, #0x03BF
    bl .Lemit
    movz w0, #0xA8C1, lsl #16
    movk w0, #0x53F3
    bl .Lemit
    movz w0, #0xA8C1, lsl #16
    movk w0, #0x7BFD
    bl .Lemit
    movz w0, #0xD65F, lsl #16
    movk w0, #0x03C0
    bl .Lemit

    ldr x1, [x19, #COMP_SCOPE_N]
    lsl x1, x1, #3
    add x1, x1, #15
    and x1, x1, #~15
    cmp x1, #16
    b.hs 3f
    mov x1, #16
3:
    movz w0, #0xD100, lsl #16
    movk w0, #0x03FF
    orr w0, w0, w1, lsl #10
    ldr x2, [x19, #COMP_CODE]
    str w0, [x2, x22, lsl #2]

    ldr x25, [x19, #COMP_CAP_N]

    ldp x2, x3, [sp, #48]
    str x2, [x19, #COMP_IS_FN]
    str x3, [x19, #COMP_SCOPE_PTR]
    ldp x2, x3, [sp, #64]
    str x2, [x19, #COMP_SCOPE_N]
    str x3, [x19, #COMP_PARENT_PTR]
    ldp x2, x3, [sp, #80]
    str x2, [x19, #COMP_PARENT_N]
    str x3, [x19, #COMP_CAP_PTR]
    ldp x2, x3, [sp, #96]
    str x2, [x19, #COMP_CAP_N]
    str x3, [x19, #COMP_LOOP_PATCH_PTR]
    ldr x2, [sp, #112]
    str x2, [x19, #COMP_LOOP_NPATCH]

    mov w0, #TOK_RPAREN
    bl .Lexpect

    movz w0, #0xF841, lsl #16
    movk w0, #0x07E4            // end -> x4
    bl .Lemit
    movz w0, #0xF841, lsl #16
    movk w0, #0x07E3            // start -> x3
    bl .Lemit

    mov x26, #0
    cbz x25, 4f
    lsl x26, x25, #3
    add x26, x26, #15
    and x26, x26, #~15
    movz w0, #0xD100, lsl #16
    movk w0, #0x03FF
    orr w0, w0, w26, lsl #10
    bl .Lemit
    mov x20, #0
5:
    cmp x20, x25
    b.hs 6f
    add x2, sp, #2176
    lsl x3, x20, #4
    ldr w4, [x2, x3]
    add w5, w4, #1
    lsl w5, w5, #3
    movz w0, #0xD100, lsl #16
    movk w0, #0x03A9
    orr w0, w0, w5, lsl #10
    bl .Lemit
    movz w0, #0xF940, lsl #16
    movk w0, #0x0129
    bl .Lemit
    movz w0, #0xF900, lsl #16
    movk w0, #0x03E9
    orr w0, w0, w20, lsl #10
    bl .Lemit
    add x20, x20, #1
    b 5b
6:
    movz w0, #0x9100, lsl #16
    movk w0, #0x03E2
    bl .Lemit
    b 7f
4:
    movz w0, #0xD280, lsl #16
    movk w0, #0x0002
    bl .Lemit
7:
    movz w0, #0xAA13, lsl #16
    movk w0, #0x03E0
    bl .Lemit
    bl .Lcur_word
    mov x1, x21
    mov w2, #RELOC_ADR_X1
    bl .Ladd_reloc
    movz w0, #0x1000, lsl #16
    movk w0, #0x0001
    bl .Lemit
    movz w0, #0xD280, lsl #16
    movk w0, #0x0005
    orr w0, w0, #(PAR_KIND_FOR << 5)
    bl .Lemit
    adrp x0, _rush_par_range_exec@GOTPAGE
    ldr x0, [x0, _rush_par_range_exec@GOTPAGEOFF]
    bl .Lemit_call_abs
    cbz x26, 8f
    movz w0, #0x9100, lsl #16
    movk w0, #0x03FF
    orr w0, w0, w26, lsl #10
    bl .Lemit
8:
    ldp x26, x27, [sp, #32]
    ldp x24, x25, [sp, #16]
    ldp x22, x23, [sp, #0]
    add sp, sp, #2816
    mov w0, #TY_INT
    ldp x20, x21, [sp, #16]
    ldp x29, x30, [sp], #32
    ret

// =========================================================================
// Unary: -, !, await
// =========================================================================
.Lparse_unary:
    stp x29, x30, [sp, #-32]!
    mov x29, sp
    str x20, [sp, #16]

    bl .Lpeek_kind
    cmp w0, #TOK_MINUS
    b.ne 1f
    bl .Ladvance
    bl .Lparse_unary
    mov w20, w0
    cmp w20, #TY_FLOAT
    b.eq 11f
    // neg x0, x0 = 0xCB0003E0
    movz w0, #0xCB00, lsl #16
    movk w0, #0x03E0
    bl .Lemit
    mov w0, w20
    mov w1, #0
    b .Lu_done
11:
    // fneg d0, d0 = 0x1E614000
    movz w0, #0x1E61, lsl #16
    movk w0, #0x4000
    bl .Lemit
    mov w0, #TY_FLOAT
    mov w1, #0
    b .Lu_done
1:
    cmp w0, #TOK_BANG
    b.ne 2f
    bl .Ladvance
    bl .Lparse_unary
    bl .Lcoerce_bool_x0
    // cmp x0, #0; cset x0, eq (0x9A9F17E0)
    movz w0, #0xF100, lsl #16
    movk w0, #0x001F
    bl .Lemit
    movz w0, #0x9A9F, lsl #16
    movk w0, #0x17E0
    bl .Lemit
    mov w0, #TY_INT
    mov w1, #0
    b .Lu_done
2:
    cmp w0, #TOK_KW_AWAIT
    b.ne 3f
    bl .Ladvance
    bl .Lparse_unary
    mov w20, w0
    cmp w20, #TY_TASK_INT
    b.eq 21f
    cmp w20, #TY_TASK_FLOAT
    b.ne 22f
21:
    adrp x0, _rush_jit_await@GOTPAGE
    ldr x0, [x0, _rush_jit_await@GOTPAGEOFF]
    bl .Lemit_call_abs
    cmp w20, #TY_TASK_FLOAT
    b.ne 23f
    movz w0, #0x9E67, lsl #16   // fmov d0, x0
    bl .Lemit
    mov w0, #TY_FLOAT
    mov w1, #0
    b .Lu_done
23:
    mov w0, #TY_INT
    mov w1, #0
    b .Lu_done
22:
    mov w0, w20
    mov w1, #0
    b .Lu_done
3:
    bl .Lparse_primary
.Lu_done:
    ldr x20, [sp, #16]
    ldp x29, x30, [sp], #32
    ret

// =========================================================================
// Binary Ops: *, /, %, +, -, cmp, eq, &&, ||, =
// Each returns w0 = ty, w1 = 1 iff last op was float mul (for FMA fusion)
// =========================================================================
.Lparse_mul:
    stp x29, x30, [sp, #-32]!
    mov x29, sp
    stp x20, x21, [sp, #16]
    bl .Lparse_unary
    mov w20, w0                 // lhs_ty
    mov w21, w1                 // is_fmul
.Lm_loop:
    bl .Lpeek_kind
    cmp w0, #TOK_STAR
    b.eq .Lm_star
    cmp w0, #TOK_SLASH
    b.eq .Lm_slash
    cmp w0, #TOK_PERCENT
    b.eq .Lm_pct
    mov w0, w20
    mov w1, w21
    ldp x20, x21, [sp, #16]
    ldp x29, x30, [sp], #32
    ret
.Lm_star:
    mov w2, #0
    // Fast-path: TY_INT * 2 -> add x0, x0, x0 (no stack spill)
    cmp w20, #TY_INT
    b.ne .Lm_bin
    mov w0, #1
    bl .Lpeek_at
    cbz x0, .Lm_star_slow
    ldr w3, [x0, #TOK_KIND_OFF]
    cmp w3, #TOK_INT
    b.ne .Lm_star_slow
    ldr x4, [x0, #TOK_VAL_OFF]
    cmp x4, #2
    b.ne .Lm_star_slow
    bl .Ladvance                // '*'
    bl .Ladvance                // '2'
    movz w0, #0x8B00, lsl #16   // add x0, x0, x0
    bl .Lemit
    mov w20, #TY_INT
    mov w21, #0
    b .Lm_loop
.Lm_star_slow:
    mov w2, #0
    b .Lm_bin
.Lm_slash:
    mov w2, #1
    b .Lm_bin
.Lm_pct:
    mov w2, #2
.Lm_bin:
    stp x2, x20, [sp, #-16]!
    mov w0, w20
    bl .Lemit_push
    bl .Ladvance
    bl .Lparse_unary
    mov w21, w0                 // rhs_ty
    ldp x2, x20, [sp], #16      // w2=op, w20=lhs_ty

    // If either side is float (and not modulo), promote to f64
    cmp w2, #2
    b.eq .Lm_int_only
    cmp w20, #TY_FLOAT
    b.eq .Lm_flt
    cmp w21, #TY_FLOAT
    b.eq .Lm_flt
.Lm_int_only:
    // ldr x1, [sp], #16 = 0xF84107E1
    stp x2, xzr, [sp, #-16]!
    movz w0, #0xF841, lsl #16
    movk w0, #0x07E1
    bl .Lemit
    ldp x2, xzr, [sp], #16
    cbnz w2, 1f
    movz w0, #0x9B00, lsl #16
    movk w0, #0x7C20            // mul x0, x1, x0
    bl .Lemit
    mov w20, #TY_INT
    mov w21, #0
    b .Lm_loop
1:
    cmp w2, #1
    b.ne 2f
    movz w0, #0x9AC0, lsl #16
    movk w0, #0x0C20            // sdiv x0, x1, x0
    bl .Lemit
    mov w20, #TY_INT
    mov w21, #0
    b .Lm_loop
2:
    // mod: sdiv x9, x1, x0; msub x0, x9, x0, x1
    movz w0, #0x9AC0, lsl #16
    movk w0, #0x0C29
    bl .Lemit
    movz w0, #0x9B00, lsl #16
    movk w0, #0x8520
    bl .Lemit
    mov w20, #TY_INT
    mov w21, #0
    b .Lm_loop

.Lm_flt:
    // Promote rhs if int, pop lhs to d1 (or pop x1 + scvtf d1, x1)
    stp x2, xzr, [sp, #-16]!
    mov w0, w21
    bl .Lcoerce_d0
    cmp w20, #TY_FLOAT
    b.eq 3f
    movz w0, #0xF841, lsl #16
    movk w0, #0x07E1            // ldr x1, [sp], #16
    bl .Lemit
    movz w0, #0x9E62, lsl #16
    movk w0, #0x0021            // scvtf d1, x1
    bl .Lemit
    b 4f
3:
    movz w0, #0xFC41, lsl #16
    movk w0, #0x07E1            // ldr d1, [sp], #16
    bl .Lemit
4:
    ldp x2, xzr, [sp], #16
    cbnz w2, 5f
    movz w0, #0x1E60, lsl #16
    movk w0, #0x0820            // fmul d0, d1, d0
    bl .Lemit
    mov w20, #TY_FLOAT
    mov w21, #1                 // is_fmul = 1!
    b .Lm_loop
5:
    movz w0, #0x1E60, lsl #16
    movk w0, #0x1820            // fdiv d0, d1, d0
    bl .Lemit
    mov w20, #TY_FLOAT
    mov w21, #0
    b .Lm_loop

// Add / Sub with hardware FMA fusion (c + a*b -> fmadd d0, d1, d0, d2; c - a*b -> fmsub)
.Lparse_add:
    stp x29, x30, [sp, #-32]!
    mov x29, sp
    stp x20, x21, [sp, #16]
    bl .Lparse_mul
    mov w20, w0                 // lhs_ty
.La_loop:
    bl .Lpeek_kind
    cmp w0, #TOK_PLUS
    b.eq .La_plus
    cmp w0, #TOK_MINUS
    b.eq .La_minus
    mov w0, w20
    ldp x20, x21, [sp, #16]
    ldp x29, x30, [sp], #32
    ret
.La_plus:
    mov w2, #0
    b .La_try_imm
.La_minus:
    mov w2, #1
.La_try_imm:
    cmp w20, #TY_INT
    b.ne .La_bin
    stp x2, xzr, [sp, #-16]!
    mov w0, #1
    bl .Lpeek_at
    cbz x0, .La_imm_slow
    ldr w3, [x0, #TOK_KIND_OFF]
    cmp w3, #TOK_INT
    b.ne .La_imm_slow
    ldr x21, [x0, #TOK_VAL_OFF]
    cmp x21, #4095
    b.hi .La_imm_slow
    mov w0, #2
    bl .Lpeek_at
    cbz x0, .La_imm_ok
    ldr w3, [x0, #TOK_KIND_OFF]
    cmp w3, #TOK_STAR
    b.eq .La_imm_slow
    cmp w3, #TOK_SLASH
    b.eq .La_imm_slow
    cmp w3, #TOK_PERCENT
    b.eq .La_imm_slow
.La_imm_ok:
    bl .Ladvance                // op
    bl .Ladvance                // TOK_INT
    ldp x2, xzr, [sp], #16
    cbnz w2, .La_imm_sub
    movz w0, #0x9100, lsl #16   // add x0, x0, #imm12
    b .La_imm_emit
.La_imm_sub:
    movz w0, #0xD100, lsl #16   // sub x0, x0, #imm12
.La_imm_emit:
    orr w0, w0, w21, lsl #10
    bl .Lemit
    mov w20, #TY_INT
    b .La_loop
.La_imm_slow:
    ldp x2, xzr, [sp], #16
.La_bin:
    stp x2, x20, [sp, #-16]!
    mov w0, w20
    bl .Lemit_push
    bl .Ladvance
    bl .Lparse_mul              // w0=rhs_ty, w1=rhs_is_fmul
    mov w21, w0
    ldp x2, x20, [sp], #16      // w2=op, w20=lhs_ty

    // Check FMA fusion: lhs_ty==FLOAT && rhs_ty==FLOAT && w1==1 && last_insn==0x1E600820
    cmp w1, #1
    b.ne .La_nofma
    cmp w20, #TY_FLOAT
    b.ne .La_nofma
    cmp w21, #TY_FLOAT
    b.ne .La_nofma
    stp x2, xzr, [sp, #-16]!
    bl .Llast_insn
    movz w3, #0x1E60, lsl #16
    movk w3, #0x0820
    cmp w0, w3
    b.ne .La_pop_nofma
    // FUSE!
    bl .Lunemit_one
    movz w0, #0xFC41, lsl #16
    movk w0, #0x07E2            // ldr d2, [sp], #16
    bl .Lemit
    ldp x2, xzr, [sp], #16
    cbnz w2, 1f
    movz w0, #0x1F40, lsl #16
    movk w0, #0x0820            // fmadd d0, d1, d0, d2
    bl .Lemit
    mov w20, #TY_FLOAT
    b .La_loop
1:
    movz w0, #0x1F40, lsl #16
    movk w0, #0x8820            // fmsub d0, d1, d0, d2
    bl .Lemit
    mov w20, #TY_FLOAT
    b .La_loop

.La_pop_nofma:
    ldp x2, xzr, [sp], #16
.La_nofma:
    cmp w20, #TY_FLOAT
    b.eq .La_flt
    cmp w21, #TY_FLOAT
    b.eq .La_flt
    stp x2, xzr, [sp, #-16]!
    movz w0, #0xF841, lsl #16
    movk w0, #0x07E1            // ldr x1, [sp], #16
    bl .Lemit
    ldp x2, xzr, [sp], #16
    cbnz w2, 2f
    movz w0, #0x8B00, lsl #16
    movk w0, #0x0020            // add x0, x1, x0
    bl .Lemit
    mov w20, #TY_INT
    b .La_loop
2:
    movz w0, #0xCB00, lsl #16
    movk w0, #0x0020            // sub x0, x1, x0
    bl .Lemit
    mov w20, #TY_INT
    b .La_loop

.La_flt:
    stp x2, xzr, [sp, #-16]!
    mov w0, w21
    bl .Lcoerce_d0
    cmp w20, #TY_FLOAT
    b.eq 3f
    movz w0, #0xF841, lsl #16
    movk w0, #0x07E1
    bl .Lemit
    movz w0, #0x9E62, lsl #16
    movk w0, #0x0021
    bl .Lemit
    b 4f
3:
    movz w0, #0xFC41, lsl #16
    movk w0, #0x07E1
    bl .Lemit
4:
    ldp x2, xzr, [sp], #16
    cbnz w2, 5f
    movz w0, #0x1E60, lsl #16
    movk w0, #0x2820            // fadd d0, d1, d0
    bl .Lemit
    mov w20, #TY_FLOAT
    b .La_loop
5:
    movz w0, #0x1E60, lsl #16
    movk w0, #0x3820            // fsub d0, d1, d0
    bl .Lemit
    mov w20, #TY_FLOAT
    b .La_loop

// Comparisons: <, <=, >, >=, ==, != (helper takes w2=is_eq_level)
.Lparse_cmp:
    stp x29, x30, [sp, #-32]!
    mov x29, sp
    stp x20, x21, [sp, #16]
    bl .Lparse_add
    mov w20, w0
.Lc_loop:
    bl .Lpeek_kind
    cmp w0, #TOK_LT
    b.eq 1f
    cmp w0, #TOK_LE
    b.eq 2f
    cmp w0, #TOK_GT
    b.eq 3f
    cmp w0, #TOK_GE
    b.eq 4f
    mov w0, w20
    ldp x20, x21, [sp, #16]
    ldp x29, x30, [sp], #32
    ret
1:
    mov w2, #0
    b .Lc_try_imm
2:
    mov w2, #1
    b .Lc_try_imm
3:
    mov w2, #2
    b .Lc_try_imm
4:
    mov w2, #3
.Lc_try_imm:
    cmp w20, #TY_INT
    b.ne .Lc_bin
    stp x2, xzr, [sp, #-16]!
    mov w0, #1
    bl .Lpeek_at
    cbz x0, .Lc_imm_slow
    ldr w3, [x0, #TOK_KIND_OFF]
    cmp w3, #TOK_INT
    b.ne .Lc_imm_slow
    ldr x21, [x0, #TOK_VAL_OFF]
    cmp x21, #4095
    b.hi .Lc_imm_slow
    mov w0, #2
    bl .Lpeek_at
    cbz x0, .Lc_imm_ok
    ldr w3, [x0, #TOK_KIND_OFF]
    cmp w3, #TOK_STAR
    b.eq .Lc_imm_slow
    cmp w3, #TOK_SLASH
    b.eq .Lc_imm_slow
    cmp w3, #TOK_PERCENT
    b.eq .Lc_imm_slow
    cmp w3, #TOK_PLUS
    b.eq .Lc_imm_slow
    cmp w3, #TOK_MINUS
    b.eq .Lc_imm_slow
.Lc_imm_ok:
    bl .Ladvance
    bl .Ladvance
    movz w0, #0xF100, lsl #16
    movk w0, #0x001F            // cmp x0, #imm12
    orr w0, w0, w21, lsl #10
    bl .Lemit
    ldp x2, xzr, [sp], #16
    cmp w2, #0
    b.ne 30f
    mov w3, #0xA
    b 39f
30: cmp w2, #1
    b.ne 31f
    mov w3, #0xC
    b 39f
31: cmp w2, #2
    b.ne 32f
    mov w3, #0xD
    b 39f
32: mov w3, #0xB
39:
    movz w0, #0x9A9F, lsl #16
    movk w0, #0x07E0
    orr w0, w0, w3, lsl #12
    bl .Lemit
    mov w20, #TY_INT
    b .Lc_loop
.Lc_imm_slow:
    ldp x2, xzr, [sp], #16
.Lc_bin:
    stp x2, x20, [sp, #-16]!
    mov w0, w20
    bl .Lemit_push
    bl .Ladvance
    bl .Lparse_add
    mov w21, w0
    ldp x2, x20, [sp], #16
    cmp w20, #TY_FLOAT
    b.eq .Lc_flt
    cmp w21, #TY_FLOAT
    b.eq .Lc_flt
    stp x2, xzr, [sp, #-16]!
    movz w0, #0xF841, lsl #16
    movk w0, #0x07E1
    bl .Lemit
    movz w0, #0xEB00, lsl #16
    movk w0, #0x003F            // cmp x1, x0
    bl .Lemit
    ldp x2, xzr, [sp], #16
    // Map w2 (0..3) -> inv_cond: 0->0xA, 1->0xC, 2->0xD, 3->0xB
    cmp w2, #0
    b.ne 10f
    mov w3, #0xA
    b 19f
10:
    cmp w2, #1
    b.ne 11f
    mov w3, #0xC
    b 19f
11:
    cmp w2, #2
    b.ne 12f
    mov w3, #0xD
    b 19f
12:
    mov w3, #0xB
19:
    movz w0, #0x9A9F, lsl #16
    movk w0, #0x07E0
    orr w0, w0, w3, lsl #12
    bl .Lemit
    mov w20, #TY_INT
    b .Lc_loop

.Lc_flt:
    stp x2, xzr, [sp, #-16]!
    mov w0, w21
    bl .Lcoerce_d0
    cmp w20, #TY_FLOAT
    b.eq 20f
    movz w0, #0xF841, lsl #16
    movk w0, #0x07E1
    bl .Lemit
    movz w0, #0x9E62, lsl #16
    movk w0, #0x0021
    bl .Lemit
    b 21f
20:
    movz w0, #0xFC41, lsl #16
    movk w0, #0x07E1
    bl .Lemit
21:
    movz w0, #0x1E60, lsl #16
    movk w0, #0x2020            // fcmp d1, d0
    bl .Lemit
    ldp x2, xzr, [sp], #16
    cmp w2, #0
    b.ne 22f
    mov w3, #0x5
    b 29f
22:
    cmp w2, #1
    b.ne 23f
    mov w3, #0x8
    b 29f
23:
    cmp w2, #2
    b.ne 24f
    mov w3, #0xD
    b 29f
24:
    mov w3, #0xB
29:
    movz w0, #0x9A9F, lsl #16
    movk w0, #0x07E0
    orr w0, w0, w3, lsl #12
    bl .Lemit
    mov w20, #TY_INT
    b .Lc_loop

.Lparse_eq:
    stp x29, x30, [sp, #-32]!
    mov x29, sp
    stp x20, x21, [sp, #16]
    bl .Lparse_cmp
    mov w20, w0
.Le_loop:
    bl .Lpeek_kind
    cmp w0, #TOK_EQEQ
    b.eq 1f
    cmp w0, #TOK_NEQ
    b.eq 2f
    mov w0, w20
    ldp x20, x21, [sp, #16]
    ldp x29, x30, [sp], #32
    ret
1:
    mov w2, #0
    b .Le_try_imm
2:
    mov w2, #1
.Le_try_imm:
    cmp w20, #TY_INT
    b.ne .Le_bin
    stp x2, xzr, [sp, #-16]!
    mov w0, #1
    bl .Lpeek_at
    cbz x0, .Le_imm_slow
    ldr w3, [x0, #TOK_KIND_OFF]
    cmp w3, #TOK_INT
    b.ne .Le_imm_slow
    ldr x21, [x0, #TOK_VAL_OFF]
    cmp x21, #4095
    b.hi .Le_imm_slow
    mov w0, #2
    bl .Lpeek_at
    cbz x0, .Le_imm_ok
    ldr w3, [x0, #TOK_KIND_OFF]
    cmp w3, #TOK_STAR
    b.eq .Le_imm_slow
    cmp w3, #TOK_SLASH
    b.eq .Le_imm_slow
    cmp w3, #TOK_PERCENT
    b.eq .Le_imm_slow
    cmp w3, #TOK_PLUS
    b.eq .Le_imm_slow
    cmp w3, #TOK_MINUS
    b.eq .Le_imm_slow
    cmp w3, #TOK_LT
    b.eq .Le_imm_slow
    cmp w3, #TOK_LE
    b.eq .Le_imm_slow
    cmp w3, #TOK_GT
    b.eq .Le_imm_slow
    cmp w3, #TOK_GE
    b.eq .Le_imm_slow
.Le_imm_ok:
    bl .Ladvance
    bl .Ladvance
    movz w0, #0xF100, lsl #16
    movk w0, #0x001F            // cmp x0, #imm12
    orr w0, w0, w21, lsl #10
    bl .Lemit
    ldp x2, xzr, [sp], #16
    cbnz w2, 43f
    movz w0, #0x9A9F, lsl #16
    movk w0, #0x17E0            // cset x0, eq
    b 44f
43:
    movz w0, #0x9A9F, lsl #16
    movk w0, #0x07E0            // cset x0, ne
44:
    bl .Lemit
    mov w20, #TY_INT
    b .Le_loop
.Le_imm_slow:
    ldp x2, xzr, [sp], #16
.Le_bin:
    stp x2, x20, [sp, #-16]!
    mov w0, w20
    bl .Lemit_push
    bl .Ladvance
    bl .Lparse_cmp
    mov w21, w0
    ldp x2, x20, [sp], #16
    cmp w20, #TY_FLOAT
    b.eq .Le_flt
    cmp w21, #TY_FLOAT
    b.eq .Le_flt
    stp x2, xzr, [sp, #-16]!
    movz w0, #0xF841, lsl #16
    movk w0, #0x07E1
    bl .Lemit
    movz w0, #0xEB00, lsl #16
    movk w0, #0x003F
    bl .Lemit
    ldp x2, xzr, [sp], #16
    cbnz w2, 3f
    movz w0, #0x9A9F, lsl #16
    movk w0, #0x17E0            // cset x0, eq
    b 4f
3:
    movz w0, #0x9A9F, lsl #16
    movk w0, #0x07E0            // cset x0, ne
4:
    bl .Lemit
    mov w20, #TY_INT
    b .Le_loop
.Le_flt:
    stp x2, xzr, [sp, #-16]!
    mov w0, w21
    bl .Lcoerce_d0
    cmp w20, #TY_FLOAT
    b.eq 5f
    movz w0, #0xF841, lsl #16
    movk w0, #0x07E1
    bl .Lemit
    movz w0, #0x9E62, lsl #16
    movk w0, #0x0021
    bl .Lemit
    b 6f
5:
    movz w0, #0xFC41, lsl #16
    movk w0, #0x07E1
    bl .Lemit
6:
    movz w0, #0x1E60, lsl #16
    movk w0, #0x2020
    bl .Lemit
    ldp x2, xzr, [sp], #16
    cbnz w2, 7f
    movz w0, #0x9A9F, lsl #16
    movk w0, #0x17E0
    b 8f
7:
    movz w0, #0x9A9F, lsl #16
    movk w0, #0x07E0
8:
    bl .Lemit
    mov w20, #TY_INT
    b .Le_loop

// Short-circuit && and ||
.Lparse_and:
    stp x29, x30, [sp, #-32]!
    mov x29, sp
    stp x20, x21, [sp, #16]
    bl .Lparse_eq
    mov w20, w0
.Land_loop:
    mov w0, #TOK_AND
    bl .Lmatch
    cbz w0, .Land_done
    mov w0, w20
    bl .Lcoerce_bool_x0
    bl .Lcur_word
    mov x21, x0
    movz w0, #0xB400, lsl #16   // cbz x0, false
    bl .Lemit
    bl .Lparse_eq
    bl .Lcoerce_bool_x0
    // cmp x0, #0; cset x0, ne (normalize to 0/1)
    movz w0, #0xF100, lsl #16
    movk w0, #0x001F
    bl .Lemit
    movz w0, #0x9A9F, lsl #16
    movk w0, #0x07E0
    bl .Lemit
    bl .Lcur_word
    mov x1, x0
    mov x0, x21
    mov w2, #1
    bl .Lpatch_word
    mov w20, #TY_INT
    b .Land_loop
.Land_done:
    mov w0, w20
    ldp x20, x21, [sp, #16]
    ldp x29, x30, [sp], #32
    ret

.Lparse_or:
    stp x29, x30, [sp, #-32]!
    mov x29, sp
    stp x20, x21, [sp, #16]
    bl .Lparse_and
    mov w20, w0
.Lor_loop:
    mov w0, #TOK_OR
    bl .Lmatch
    cbz w0, .Lor_done
    mov w0, w20
    bl .Lcoerce_bool_x0
    movz w0, #0xF100, lsl #16
    movk w0, #0x001F
    bl .Lemit
    movz w0, #0x9A9F, lsl #16
    movk w0, #0x07E0            // normalize lhs to 0/1
    bl .Lemit
    bl .Lcur_word
    mov x21, x0
    movz w0, #0xB500, lsl #16   // cbnz x0, true
    bl .Lemit
    bl .Lparse_and
    bl .Lcoerce_bool_x0
    movz w0, #0xF100, lsl #16
    movk w0, #0x001F
    bl .Lemit
    movz w0, #0x9A9F, lsl #16
    movk w0, #0x07E0
    bl .Lemit
    bl .Lcur_word
    mov x1, x0
    mov x0, x21
    mov w2, #1
    bl .Lpatch_word
    mov w20, #TY_INT
    b .Lor_loop
.Lor_done:
    mov w0, w20
    ldp x20, x21, [sp, #16]
    ldp x29, x30, [sp], #32
    ret

// Assignment: ident (= | += | -= | *= | /=) expr
.Lparse_expr:
    stp x29, x30, [sp, #-64]!
    mov x29, sp
    stp x20, x21, [sp, #16]
    stp x22, x23, [sp, #32]
    stp x24, x25, [sp, #48]

    bl .Lpeek_kind
    cmp w0, #TOK_IDENT
    b.ne .Lpe_or
    bl .Lpeek_next_kind
    cmp w0, #TOK_EQ
    b.eq .Lpe_assign
    cmp w0, #TOK_PLUS_EQ
    b.eq .Lpe_assign
    cmp w0, #TOK_MINUS_EQ
    b.eq .Lpe_assign
    cmp w0, #TOK_STAR_EQ
    b.eq .Lpe_assign
    cmp w0, #TOK_SLASH_EQ
    b.eq .Lpe_assign
    b .Lpe_or

.Lpe_assign:
    mov w21, w0                 // op kind
    bl .Lcur_tok
    mov x20, x0                 // var tok
    bl .Ladvance                // ident
    bl .Ladvance                // op
    mov x0, x20
    bl .Lresolve_local
    cmp w1, #-1
    b.eq .Lpe_err
    mov w22, w0                 // slot
    mov w23, w1                 // var_ty
    cmp w21, #TOK_EQ
    b.eq .Lpe_eq
    // Compound assign: load var, push, eval rhs, combine
    mov w0, w22
    mov w1, w23
    bl .Lemit_load_local
    mov w0, w23
    bl .Lemit_push
    bl .Lparse_expr
    mov w24, w0                 // rhs_ty
    cmp w23, #TY_FLOAT
    b.eq .Lpe_cflt
    // int compound
    movz w0, #0xF841, lsl #16
    movk w0, #0x07E1
    bl .Lemit
    cmp w21, #TOK_PLUS_EQ
    b.ne 1f
    movz w0, #0x8B00, lsl #16
    movk w0, #0x0020
    b 4f
1:
    cmp w21, #TOK_MINUS_EQ
    b.ne 2f
    movz w0, #0xCB00, lsl #16
    movk w0, #0x0020
    b 4f
2:
    cmp w21, #TOK_STAR_EQ
    b.ne 3f
    movz w0, #0x9B00, lsl #16
    movk w0, #0x7C20
    b 4f
3:
    movz w0, #0x9AC0, lsl #16
    movk w0, #0x0C20
4:
    bl .Lemit
    mov w0, w22
    mov w1, #TY_INT
    bl .Lemit_store_local
    mov w0, #TY_INT
    b .Lpe_ret

.Lpe_cflt:
    mov w0, w24
    bl .Lcoerce_d0
    movz w0, #0xFC41, lsl #16
    movk w0, #0x07E1
    bl .Lemit
    cmp w21, #TOK_PLUS_EQ
    b.ne 5f
    movz w0, #0x1E60, lsl #16
    movk w0, #0x2820
    b 8f
5:
    cmp w21, #TOK_MINUS_EQ
    b.ne 6f
    movz w0, #0x1E60, lsl #16
    movk w0, #0x3820
    b 8f
6:
    cmp w21, #TOK_STAR_EQ
    b.ne 7f
    movz w0, #0x1E60, lsl #16
    movk w0, #0x0820
    b 8f
7:
    movz w0, #0x1E60, lsl #16
    movk w0, #0x1820
8:
    bl .Lemit
    mov w0, w22
    mov w1, #TY_FLOAT
    bl .Lemit_store_local
    mov w0, #TY_FLOAT
    b .Lpe_ret

.Lpe_eq:
    bl .Lparse_expr
    mov w23, w0
    // Update local entry type in COMP_SCOPE_PTR
    ldr x1, [x19, #COMP_SCOPE_PTR]
    lsl x2, x22, #5
    add x1, x1, x2
    str w23, [x1, #LOC_TY_OFF]
    mov w0, w22
    mov w1, w23
    bl .Lemit_store_local
    mov w0, w23
    b .Lpe_ret

.Lpe_err:
    mov x0, #-1
    str x0, [x19, #COMP_ERR]
    mov w0, #TY_INT
    b .Lpe_ret

.Lpe_or:
    bl .Lparse_or
.Lpe_ret:
    ldp x24, x25, [sp, #48]
    ldp x22, x23, [sp, #32]
    ldp x20, x21, [sp, #16]
    ldp x29, x30, [sp], #64
    ret

// =========================================================================
// Statements & Blocks: if, while, for, let/mut/const, return, break
// =========================================================================
.Lparse_if:
    stp x29, x30, [sp, #-32]!
    mov x29, sp
    stp x20, x21, [sp, #16]
    bl .Ladvance                // consume 'if'
    bl .Lparse_expr
    bl .Lcoerce_bool_x0
    bl .Lcur_word
    mov x20, x0                 // patch_else
    movz w0, #0xB400, lsl #16   // cbz x0, else
    bl .Lemit
    bl .Lparse_block
    mov w0, #TOK_KW_ELSE
    bl .Lmatch
    cbz w0, 1f
    bl .Lcur_word
    mov x21, x0                 // patch_end
    movz w0, #0x1400, lsl #16   // b end
    bl .Lemit
    bl .Lcur_word
    mov x1, x0
    mov x0, x20
    mov w2, #1                  // imm19
    bl .Lpatch_word
    bl .Lpeek_kind
    cmp w0, #TOK_KW_IF
    b.ne 2f
    bl .Lparse_if
    b 3f
2:
    bl .Lparse_block
3:
    bl .Lcur_word
    mov x1, x0
    mov x0, x21
    mov w2, #0                  // B
    bl .Lpatch_word
    b 4f
1:
    bl .Lcur_word
    mov x1, x0
    mov x0, x20
    mov w2, #1
    bl .Lpatch_word
4:
    mov w0, #TY_INT
    ldp x20, x21, [sp, #16]
    ldp x29, x30, [sp], #32
    ret

.Lparse_while:
    stp x29, x30, [sp, #-32]!
    mov x29, sp
    stp x20, x21, [sp, #16]
    // Allocate 288B on stack for break patches + saved loop pointers
    sub sp, sp, #288
    ldr x2, [x19, #COMP_LOOP_PATCH_PTR]
    ldr x3, [x19, #COMP_LOOP_NPATCH]
    stp x2, x3, [sp, #256]
    mov x2, sp
    str x2, [x19, #COMP_LOOP_PATCH_PTR]
    str xzr, [x19, #COMP_LOOP_NPATCH]

    bl .Ladvance                // consume 'while'
    bl .Lcur_word
    mov x20, x0                 // loop_top
    bl .Lparse_expr
    bl .Lcoerce_bool_x0
    bl .Lcur_word
    // Record (word<<1)|1 in loop patch list
    lsl x1, x0, #1
    orr x1, x1, #1
    ldr x2, [x19, #COMP_LOOP_PATCH_PTR]
    ldr x3, [x19, #COMP_LOOP_NPATCH]
    str x1, [x2, x3, lsl #3]
    add x3, x3, #1
    str x3, [x19, #COMP_LOOP_NPATCH]
    movz w0, #0xB400, lsl #16   // cbz x0, exit
    bl .Lemit

    bl .Lparse_block

    bl .Lcur_word
    sub x1, x20, x0
    movz w2, #0x03FF, lsl #16
    movk w2, #0xFFFF
    and w1, w1, w2
    movz w0, #0x1400, lsl #16
    orr w0, w0, w1
    bl .Lemit

    // Patch all loop exits/breaks
    bl .Lcur_word
    mov x21, x0
    ldr x2, [x19, #COMP_LOOP_PATCH_PTR]
    ldr x3, [x19, #COMP_LOOP_NPATCH]
    mov x4, #0
1:
    cmp x4, x3
    b.hs 2f
    ldr x5, [x2, x4, lsl #3]
    lsr x0, x5, #1
    and w5, w5, #1
    mov w2, w5                  // 0=B, 1=imm19
    mov x1, x21
    stp x2, x3, [sp, #-32]!
    str x4, [sp, #16]
    bl .Lpatch_word
    ldr x4, [sp, #16]
    ldp x2, x3, [sp], #32
    ldr x2, [x19, #COMP_LOOP_PATCH_PTR]
    add x4, x4, #1
    b 1b
2:
    ldp x2, x3, [sp, #256]
    str x2, [x19, #COMP_LOOP_PATCH_PTR]
    str x3, [x19, #COMP_LOOP_NPATCH]
    add sp, sp, #288
    ldp x20, x21, [sp, #16]
    ldp x29, x30, [sp], #32
    ret

.Lparse_for:
    stp x29, x30, [sp, #-32]!
    mov x29, sp
    stp x20, x21, [sp, #16]
    sub sp, sp, #304
    stp x22, x23, [sp, #272]
    ldr x2, [x19, #COMP_LOOP_PATCH_PTR]
    ldr x3, [x19, #COMP_LOOP_NPATCH]
    stp x2, x3, [sp, #256]
    mov x2, sp
    str x2, [x19, #COMP_LOOP_PATCH_PTR]
    str xzr, [x19, #COMP_LOOP_NPATCH]

    bl .Ladvance                // consume 'for'
    bl .Lcur_tok
    mov x20, x0                 // iter var tok
    mov w0, #TOK_IDENT
    bl .Lexpect
    mov w0, #TOK_KW_IN
    bl .Lexpect
    bl .Lcur_tok
    adrp x1, .Ls_range_iter@PAGE
    add x1, x1, .Ls_range_iter@PAGEOFF
    mov w2, #10
    bl .Ltok_eq
    cbz w0, .Lfor_err
    bl .Ladvance
    mov w0, #TOK_LPAREN
    bl .Lexpect
    bl .Lparse_expr             // start
    mov x0, x20
    mov w1, #TY_INT
    bl .Ladd_local
    mov w21, w0                 // slot_i
    mov w1, #TY_INT
    bl .Lemit_store_local
    mov w0, #TOK_COMMA
    bl .Lexpect
    bl .Lparse_expr             // end
    mov x0, #0
    mov w1, #TY_INT
    bl .Ladd_local
    mov w22, w0                 // slot_end
    mov w1, #TY_INT
    bl .Lemit_store_local
    mov w0, #TOK_RPAREN
    bl .Lexpect

    bl .Lcur_word
    mov x23, x0                 // loop_top
    mov w0, w21
    mov w1, #TY_INT
    bl .Lemit_load_local        // x0 = i
    // load end -> x1
    add w2, w22, #1
    lsl w2, w2, #3
    movz w0, #0xD100, lsl #16
    movk w0, #0x03A9
    orr w0, w0, w2, lsl #10
    bl .Lemit
    movz w0, #0xF940, lsl #16
    movk w0, #0x0121
    bl .Lemit
    movz w0, #0xEB01, lsl #16
    movk w0, #0x001F            // cmp x0, x1
    bl .Lemit
    bl .Lcur_word
    lsl x1, x0, #1
    orr x1, x1, #1
    ldr x2, [x19, #COMP_LOOP_PATCH_PTR]
    ldr x3, [x19, #COMP_LOOP_NPATCH]
    str x1, [x2, x3, lsl #3]
    add x3, x3, #1
    str x3, [x19, #COMP_LOOP_NPATCH]
    movz w0, #0x5400, lsl #16
    movk w0, #0x000A            // b.ge exit
    bl .Lemit

    bl .Lparse_block

    mov w0, w21
    mov w1, #TY_INT
    bl .Lemit_load_local
    movz w0, #0x9100, lsl #16
    movk w0, #0x0400
    bl .Lemit
    mov w0, w21
    mov w1, #TY_INT
    bl .Lemit_store_local

    bl .Lcur_word
    sub x1, x23, x0
    movz w2, #0x03FF, lsl #16
    movk w2, #0xFFFF
    and w1, w1, w2
    movz w0, #0x1400, lsl #16
    orr w0, w0, w1
    bl .Lemit

    bl .Lcur_word
    mov x23, x0
    ldr x2, [x19, #COMP_LOOP_PATCH_PTR]
    ldr x3, [x19, #COMP_LOOP_NPATCH]
    mov x4, #0
1:
    cmp x4, x3
    b.hs 2f
    ldr x5, [x2, x4, lsl #3]
    lsr x0, x5, #1
    and w5, w5, #1
    mov w2, w5
    mov x1, x23
    stp x2, x3, [sp, #-32]!
    str x4, [sp, #16]
    bl .Lpatch_word
    ldr x4, [sp, #16]
    ldp x2, x3, [sp], #32
    ldr x2, [x19, #COMP_LOOP_PATCH_PTR]
    add x4, x4, #1
    b 1b
.Lfor_done:
    ldp x2, x3, [sp, #256]
    str x2, [x19, #COMP_LOOP_PATCH_PTR]
    str x3, [x19, #COMP_LOOP_NPATCH]
    ldp x22, x23, [sp, #272]
    add sp, sp, #304
    ldp x20, x21, [sp, #16]
    ldp x29, x30, [sp], #32
    ret
2:
    b .Lfor_done
.Lfor_err:
    mov x0, #-1
    str x0, [x19, #COMP_ERR]
    b .Lfor_done

// Parse one statement; returns w0 = last expr ty
.Lparse_stmt:
    stp x29, x30, [sp, #-32]!
    mov x29, sp
    stp x20, x21, [sp, #16]
    bl .Lskip_semis

    bl .Lpeek_kind
    // Skip nested fn/async fn declarations (already prescanned)
    cmp w0, #TOK_KW_FN
    b.eq .Lps_skip_fn
    cmp w0, #TOK_KW_ASYNC
    b.ne 1f
    bl .Lpeek_next_kind
    cmp w0, #TOK_KW_FN
    b.ne 1f
    bl .Ladvance
.Lps_skip_fn:
    bl .Ladvance
    bl .Ladvance
    bl .Lskip_paren_block
    mov w0, #TOK_ARROW
    bl .Lmatch
    cbz w0, 10f
    bl .Ladvance
10:
    bl .Lskip_brace_block
    mov w0, #TY_INT
    b .Lpst_done

1:
    // let / mut / const
    cmp w0, #TOK_KW_LET
    b.eq .Lps_let
    cmp w0, #TOK_KW_MUT
    b.eq .Lps_let
    cmp w0, #TOK_KW_CONST
    b.ne 2f
.Lps_let:
    bl .Ladvance
    mov w0, #TOK_KW_MUT
    bl .Lmatch                  // allow `let mut x = ...`
    bl .Lcur_tok
    mov x20, x0
    mov w0, #TOK_IDENT
    bl .Lexpect
    mov w0, #TOK_COLON
    bl .Lmatch
    cbz w0, 11f
    bl .Ladvance
11:
    mov w0, #TOK_EQ
    bl .Lexpect
    bl .Lparse_expr
    mov w21, w0                 // expr ty
    mov x0, x20
    mov w1, w21
    bl .Ladd_local              // w0 = slot
    mov w1, w21
    bl .Lemit_store_local
    mov w0, w21
    b .Lpst_done

2:
    cmp w0, #TOK_KW_IF
    b.ne 3f
    bl .Lparse_if
    b .Lpst_done
3:
    cmp w0, #TOK_KW_WHILE
    b.ne 4f
    bl .Lparse_while
    mov w0, #TY_INT
    b .Lpst_done
4:
    cmp w0, #TOK_KW_FOR
    b.ne 5f
    bl .Lparse_for
    mov w0, #TY_INT
    b .Lpst_done
5:
    cmp w0, #TOK_KW_BREAK
    b.ne 6f
    bl .Ladvance
    ldr x2, [x19, #COMP_LOOP_PATCH_PTR]
    cbz x2, 51f
    ldr x3, [x19, #COMP_LOOP_NPATCH]
    bl .Lcur_word
    lsl x0, x0, #1              // is_imm19=0 (B)
    str x0, [x2, x3, lsl #3]
    add x3, x3, #1
    str x3, [x19, #COMP_LOOP_NPATCH]
    movz w0, #0x1400, lsl #16
    bl .Lemit
51:
    mov w0, #TY_INT
    b .Lpst_done

6:
    cmp w0, #TOK_KW_RETURN
    b.ne 7f
    bl .Ladvance
    bl .Lpeek_kind
    cmp w0, #TOK_RBRACE
    b.eq 61f
    cmp w0, #TOK_SEMI
    b.eq 61f
    cbz w0, 61f
    bl .Lcur_tok
    ldr x1, [x0, #TOK_EXTRA_OFF]
    cbnz x1, 61f                // newline after `return`
    bl .Lparse_expr
    b 62f
61:
    movz w0, #0xD280, lsl #16
    bl .Lemit
    mov w0, #TY_INT
62:
    mov w21, w0
    // If inside fn/spec, update COMP_FN_RET_TY & emit b fn_epilogue
    ldr x2, [x19, #COMP_FN_RET_PATCH_PTR]
    cbz x2, .Lpst_done
    uxtw x3, w21
    str x3, [x19, #COMP_FN_RET_TY]
    ldr x3, [x19, #COMP_FN_RET_NPATCH]
    cmp x3, #32
    b.hs 63f
    bl .Lcur_word
    str x0, [x2, x3, lsl #3]
    add x3, x3, #1
    str x3, [x19, #COMP_FN_RET_NPATCH]
    movz w0, #0x1400, lsl #16
    bl .Lemit
63:
    mov w0, w21
    b .Lpst_done

7:
    bl .Lparse_expr

.Lpst_done:
    ldp x20, x21, [sp, #16]
    ldp x29, x30, [sp], #32
    ret

// Parse '{ stmt* }' -> returns w0 = last stmt ty
.Lparse_block:
    stp x29, x30, [sp, #-32]!
    mov x29, sp
    str x20, [sp, #16]
    mov w0, #TOK_LBRACE
    bl .Lexpect
    mov w20, #TY_INT
1:
    bl .Lskip_semis
    bl .Lpeek_kind
    cmp w0, #TOK_RBRACE
    b.eq 2f
    cbz w0, 2f
    bl .Lparse_stmt
    mov w20, w0
    ldr x1, [x19, #COMP_ERR]
    cbnz x1, 2f
    b 1b
2:
    mov w0, #TOK_RBRACE
    bl .Lexpect
    mov w0, w20
    ldr x20, [sp, #16]
    ldp x29, x30, [sp], #32
    ret

// =========================================================================
// ARM64 Disassembler: void _rush_asm_disasm(const uint32_t *x0_code, size_t x1_words)
// =========================================================================
.globl _rush_asm_disasm
_rush_asm_disasm:
    stp x29, x30, [sp, #-48]!
    mov x29, sp
    stp x19, x20, [sp, #16]
    stp x21, x22, [sp, #32]

    mov x19, x0
    mov x20, x1
    mov x21, #0                 // idx
1:
    cmp x21, x20
    b.hs .Ldis_done
    mov w0, #1
    adrp x1, .Ls_disasm_pre@PAGE
    add x1, x1, .Ls_disasm_pre@PAGEOFF
    bl _rush_write_cstr

    mov w0, #1
    lsl x1, x21, #2
    bl _rush_write_hex32

    mov w0, #1
    adrp x1, .Ls_disasm_sep@PAGE
    add x1, x1, .Ls_disasm_sep@PAGEOFF
    bl _rush_write_cstr

    ldr w22, [x19, x21, lsl #2]

    // Exact opcode checks
    movz w1, #0xD503, lsl #16
    movk w1, #0x201F
    cmp w22, w1
    b.ne 2f
    adrp x1, .Ls_mn_nop@PAGE
    add x1, x1, .Ls_mn_nop@PAGEOFF
    b .Ldis_prt
2:  movz w1, #0xD65F, lsl #16
    movk w1, #0x03C0
    cmp w22, w1
    b.ne 3f
    adrp x1, .Ls_mn_ret@PAGE
    add x1, x1, .Ls_mn_ret@PAGEOFF
    b .Ldis_prt
3:  movz w1, #0xD63F, lsl #16
    movk w1, #0x0200
    cmp w22, w1
    b.ne 4f
    adrp x1, .Ls_mn_blr16@PAGE
    add x1, x1, .Ls_mn_blr16@PAGEOFF
    b .Ldis_prt
4:  movz w1, #0xA9BF, lsl #16
    movk w1, #0x7BFD
    cmp w22, w1
    b.ne 5f
    adrp x1, .Ls_mn_stp_fp@PAGE
    add x1, x1, .Ls_mn_stp_fp@PAGEOFF
    b .Ldis_prt
5:  movz w1, #0xA8C1, lsl #16
    movk w1, #0x7BFD
    cmp w22, w1
    b.ne 6f
    adrp x1, .Ls_mn_ldp_fp@PAGE
    add x1, x1, .Ls_mn_ldp_fp@PAGEOFF
    b .Ldis_prt
6:  movz w1, #0xA9BF, lsl #16
    movk w1, #0x53F3
    cmp w22, w1
    b.ne 7f
    adrp x1, .Ls_mn_stp_19@PAGE
    add x1, x1, .Ls_mn_stp_19@PAGEOFF
    b .Ldis_prt
7:  movz w1, #0xA8C1, lsl #16
    movk w1, #0x53F3
    cmp w22, w1
    b.ne 8f
    adrp x1, .Ls_mn_ldp_19@PAGE
    add x1, x1, .Ls_mn_ldp_19@PAGEOFF
    b .Ldis_prt
8:  movz w1, #0x9100, lsl #16
    movk w1, #0x03FD
    cmp w22, w1
    b.ne 9f
    adrp x1, .Ls_mn_mov_fp@PAGE
    add x1, x1, .Ls_mn_mov_fp@PAGEOFF
    b .Ldis_prt
9:  movz w1, #0x9100, lsl #16
    movk w1, #0x03BF
    cmp w22, w1
    b.ne 10f
    adrp x1, .Ls_mn_mov_sp@PAGE
    add x1, x1, .Ls_mn_mov_sp@PAGEOFF
    b .Ldis_prt
10: movz w1, #0xAA00, lsl #16
    movk w1, #0x03F3
    cmp w22, w1
    b.ne 11f
    adrp x1, .Ls_mn_mov_19_0@PAGE
    add x1, x1, .Ls_mn_mov_19_0@PAGEOFF
    b .Ldis_prt
11: movz w1, #0xF81F, lsl #16
    movk w1, #0x0FE0
    cmp w22, w1
    b.ne 120f
    adrp x1, .Ls_mn_push_x0@PAGE
    add x1, x1, .Ls_mn_push_x0@PAGEOFF
    b .Ldis_prt
120: movz w1, #0xF841, lsl #16
    movk w1, #0x07E0
    cmp w22, w1
    b.ne 12f
    adrp x1, .Ls_mn_pop_x0@PAGE
    add x1, x1, .Ls_mn_pop_x0@PAGEOFF
    b .Ldis_prt
12: movz w1, #0xF841, lsl #16
    movk w1, #0x07E1
    cmp w22, w1
    b.ne 13f
    adrp x1, .Ls_mn_pop_x1@PAGE
    add x1, x1, .Ls_mn_pop_x1@PAGEOFF
    b .Ldis_prt
13: movz w1, #0xF841, lsl #16
    movk w1, #0x07E2
    cmp w22, w1
    b.ne 14f
    adrp x1, .Ls_mn_pop_x2@PAGE
    add x1, x1, .Ls_mn_pop_x2@PAGEOFF
    b .Ldis_prt
14: movz w1, #0xFC1F, lsl #16
    movk w1, #0x0FE0
    cmp w22, w1
    b.ne 15f
    adrp x1, .Ls_mn_push_d0@PAGE
    add x1, x1, .Ls_mn_push_d0@PAGEOFF
    b .Ldis_prt
15: movz w1, #0xFC41, lsl #16
    movk w1, #0x07E1
    cmp w22, w1
    b.ne 16f
    adrp x1, .Ls_mn_pop_d1@PAGE
    add x1, x1, .Ls_mn_pop_d1@PAGEOFF
    b .Ldis_prt
16: movz w1, #0xFC41, lsl #16
    movk w1, #0x07E2
    cmp w22, w1
    b.ne 17f
    adrp x1, .Ls_mn_pop_d2@PAGE
    add x1, x1, .Ls_mn_pop_d2@PAGEOFF
    b .Ldis_prt
17: movz w1, #0x1F40, lsl #16
    movk w1, #0x0820
    cmp w22, w1
    b.ne 18f
    adrp x1, .Ls_mn_fmadd@PAGE
    add x1, x1, .Ls_mn_fmadd@PAGEOFF
    b .Ldis_prt
18: movz w1, #0x1F40, lsl #16
    movk w1, #0x8820
    cmp w22, w1
    b.ne 19f
    adrp x1, .Ls_mn_fmsub@PAGE
    add x1, x1, .Ls_mn_fmsub@PAGEOFF
    b .Ldis_prt
19: movz w1, #0x1E60, lsl #16
    movk w1, #0x2820
    cmp w22, w1
    b.ne 20f
    adrp x1, .Ls_mn_fadd@PAGE
    add x1, x1, .Ls_mn_fadd@PAGEOFF
    b .Ldis_prt
20: movz w1, #0x1E60, lsl #16
    movk w1, #0x3820
    cmp w22, w1
    b.ne 21f
    adrp x1, .Ls_mn_fsub@PAGE
    add x1, x1, .Ls_mn_fsub@PAGEOFF
    b .Ldis_prt
21: movz w1, #0x1E60, lsl #16
    movk w1, #0x0820
    cmp w22, w1
    b.ne 22f
    adrp x1, .Ls_mn_fmul@PAGE
    add x1, x1, .Ls_mn_fmul@PAGEOFF
    b .Ldis_prt
22: movz w1, #0x1E60, lsl #16
    movk w1, #0x1820
    cmp w22, w1
    b.ne 23f
    adrp x1, .Ls_mn_fdiv@PAGE
    add x1, x1, .Ls_mn_fdiv@PAGEOFF
    b .Ldis_prt
23: movz w1, #0x9E66, lsl #16
    cmp w22, w1
    b.ne 24f
    adrp x1, .Ls_mn_fmov_xd@PAGE
    add x1, x1, .Ls_mn_fmov_xd@PAGEOFF
    b .Ldis_prt
24: movz w1, #0x9E67, lsl #16
    cmp w22, w1
    b.ne 25f
    adrp x1, .Ls_mn_fmov_dx@PAGE
    add x1, x1, .Ls_mn_fmov_dx@PAGEOFF
    b .Ldis_prt
25: movz w1, #0x9E62, lsl #16
    cmp w22, w1
    b.ne 26f
    adrp x1, .Ls_mn_scvtf@PAGE
    add x1, x1, .Ls_mn_scvtf@PAGEOFF
    b .Ldis_prt
26: movz w1, #0x8B00, lsl #16
    movk w1, #0x0020
    cmp w22, w1
    b.ne 27f
    adrp x1, .Ls_mn_add@PAGE
    add x1, x1, .Ls_mn_add@PAGEOFF
    b .Ldis_prt
27: movz w1, #0xCB00, lsl #16
    movk w1, #0x0020
    cmp w22, w1
    b.ne 28f
    adrp x1, .Ls_mn_sub@PAGE
    add x1, x1, .Ls_mn_sub@PAGEOFF
    b .Ldis_prt
28: movz w1, #0x9B00, lsl #16
    movk w1, #0x7C20
    cmp w22, w1
    b.ne 29f
    adrp x1, .Ls_mn_mul@PAGE
    add x1, x1, .Ls_mn_mul@PAGEOFF
    b .Ldis_prt
29: movz w1, #0xEB00, lsl #16
    movk w1, #0x003F
    cmp w22, w1
    b.ne 30f
    adrp x1, .Ls_mn_cmp_x1_x0@PAGE
    add x1, x1, .Ls_mn_cmp_x1_x0@PAGEOFF
    b .Ldis_prt
30:
    // Top-bits class decoding:
    lsr w1, w22, #26
    cmp w1, #0x05
    b.ne 31f
    adrp x1, .Ls_mn_b@PAGE
    add x1, x1, .Ls_mn_b@PAGEOFF
    b .Ldis_prt
31: cmp w1, #0x25
    b.ne 32f
    adrp x1, .Ls_mn_bl@PAGE
    add x1, x1, .Ls_mn_bl@PAGEOFF
    b .Ldis_prt
32: lsr w1, w22, #24
    cmp w1, #0xB4
    b.ne 33f
    adrp x1, .Ls_mn_cbz@PAGE
    add x1, x1, .Ls_mn_cbz@PAGEOFF
    b .Ldis_prt
33: cmp w1, #0xB5
    b.ne 34f
    adrp x1, .Ls_mn_cbnz@PAGE
    add x1, x1, .Ls_mn_cbnz@PAGEOFF
    b .Ldis_prt
34: cmp w1, #0x54
    b.ne 35f
    adrp x1, .Ls_mn_bcond@PAGE
    add x1, x1, .Ls_mn_bcond@PAGEOFF
    b .Ldis_prt
35: lsr w1, w22, #23
    mov w2, #0x1BF
    and w1, w1, w2
    cmp w1, #0x1A5
    b.ne 36f
    adrp x1, .Ls_mn_movimm@PAGE
    add x1, x1, .Ls_mn_movimm@PAGEOFF
    b .Ldis_prt
36:
    // Decode ldur/stur [x29, #-off] (9-bit imm)
    movz w2, #0xFFE0, lsl #16
    movk w2, #0x0FFF
    and w1, w22, w2
    movz w3, #0xF840, lsl #16
    movk w3, #0x03A0
    cmp w1, w3
    b.ne 361f
    adrp x1, .Ls_mn_ldur_x@PAGE
    add x1, x1, .Ls_mn_ldur_x@PAGEOFF
    b .Ldis_prt
361:
    movz w3, #0xFC40, lsl #16
    movk w3, #0x03A0
    cmp w1, w3
    b.ne 362f
    adrp x1, .Ls_mn_ldur_d@PAGE
    add x1, x1, .Ls_mn_ldur_d@PAGEOFF
    b .Ldis_prt
362:
    movz w3, #0xFC00, lsl #16
    movk w3, #0x03A0
    cmp w1, w3
    b.ne 363f
    adrp x1, .Ls_mn_stur_d@PAGE
    add x1, x1, .Ls_mn_stur_d@PAGEOFF
    b .Ldis_prt
363:
    movz w2, #0xFFE0, lsl #16
    movk w2, #0x0FE0
    and w1, w22, w2
    movz w3, #0xF800, lsl #16
    movk w3, #0x03A0
    cmp w1, w3
    b.ne 364f
    adrp x1, .Ls_mn_stur_x@PAGE
    add x1, x1, .Ls_mn_stur_x@PAGEOFF
    b .Ldis_prt
364:
    // cset x0, cond: (w22 & 0xFFFF0FFF) == 0x9A9F07E0
    movz w2, #0xFFFF, lsl #16
    movk w2, #0x0FFF
    and w1, w22, w2
    movz w3, #0x9A9F, lsl #16
    movk w3, #0x07E0
    cmp w1, w3
    b.ne 365f
    adrp x1, .Ls_mn_cset@PAGE
    add x1, x1, .Ls_mn_cset@PAGEOFF
    b .Ldis_prt
365:
    // Imm12 arith/cmp: mask 0xFFC003FF
    movz w2, #0xFFC0, lsl #16
    movk w2, #0x03FF
    and w1, w22, w2
    movz w3, #0xD100, lsl #16
    movk w3, #0x03FF            // sub sp, sp, #frame
    cmp w1, w3
    b.ne 366f
    adrp x1, .Ls_mn_sub_sp@PAGE
    add x1, x1, .Ls_mn_sub_sp@PAGEOFF
    b .Ldis_prt
366:
    movz w3, #0xD100, lsl #16
    movk w3, #0x03A9            // sub x9, x29, #off
    cmp w1, w3
    b.ne 367f
    adrp x1, .Ls_mn_sub_fp@PAGE
    add x1, x1, .Ls_mn_sub_fp@PAGEOFF
    b .Ldis_prt
367:
    movz w3, #0xD100, lsl #16   // sub x0, x0, #imm
    cmp w1, w3
    b.ne 368f
    adrp x1, .Ls_mn_sub_imm@PAGE
    add x1, x1, .Ls_mn_sub_imm@PAGEOFF
    b .Ldis_prt
368:
    movz w3, #0x9100, lsl #16   // add x0, x0, #imm
    cmp w1, w3
    b.ne 369f
    adrp x1, .Ls_mn_add_imm@PAGE
    add x1, x1, .Ls_mn_add_imm@PAGEOFF
    b .Ldis_prt
369:
    movz w3, #0xF100, lsl #16
    movk w3, #0x001F            // cmp x0, #imm
    cmp w1, w3
    b.ne 37f
    adrp x1, .Ls_mn_cmp_imm@PAGE
    add x1, x1, .Ls_mn_cmp_imm@PAGEOFF
    b .Ldis_prt
37:
    // Generic fallback `.word 0xXXXXXXXX`
    mov w0, #1
    adrp x1, .Ls_mn_word@PAGE
    add x1, x1, .Ls_mn_word@PAGEOFF
    bl _rush_write_cstr
    mov w0, #1
    mov w1, w22
    bl _rush_write_hex32
    b .Ldis_nl

.Ldis_prt:
    mov w0, #1
    bl _rush_write_cstr
.Ldis_nl:
    mov w0, #1
    adrp x1, .Ls_disasm_nl@PAGE
    add x1, x1, .Ls_disasm_nl@PAGEOFF
    bl _rush_write_cstr
    add x21, x21, #1
    b 1b

.Ldis_done:
    ldp x21, x22, [sp, #32]
    ldp x19, x20, [sp, #16]
    ldp x29, x30, [sp], #48
    ret

// =========================================================================
// Public Entry: int _rush_asm_eval(const char *x0_src, size_t x1_len, int w2_flags, RushAsmResult *x3_out)
// =========================================================================
.globl _rush_asm_eval
_rush_asm_eval:
    stp x29, x30, [sp, #-80]!
    mov x29, sp
    stp x19, x20, [sp, #16]
    stp x21, x22, [sp, #32]
    stp x23, x24, [sp, #48]
    stp x25, x26, [sp, #64]

    mov x20, x0                 // src
    mov x21, x1                 // len
    mov w22, w2                 // flags (bit 0 = --disasm)
    mov x23, x3                 // RushAsmResult*

    // Default error result
    mov x0, #-1
    str x0, [x23, #RES_OK_OFF]
    str xzr, [x23, #RES_TY_OFF]
    str xzr, [x23, #RES_VAL_OFF]
    str xzr, [x23, #RES_BYTES_OFF]

    // Allocate RushComp
    mov x0, #1
    mov x1, #COMP_SIZE
    bl _calloc
    cbz x0, .Leval_fail_early
    mov x19, x0

    // Lex source
    mov x0, x20
    mov x1, x21
    add x2, x19, #COMP_TOKS
    add x3, x19, #COMP_TOK_CNT
    bl _rush_lex
    cbnz w0, .Leval_cleanup_comp

    // Allocate MAP_JIT 512KB region
    mov x0, #0
    mov x1, #MAP_JIT_BYTES
    mov x2, #SYS_PROT_RWX
    mov x3, #SYS_MAP_JIT_FLAGS
    mov x4, #-1
    mov x5, #0
    bl _mmap
    cmp x0, #-1
    b.eq .Leval_cleanup_toks
    str x0, [x19, #COMP_CODE]

    // Enable JIT write access on compiler thread
    mov w0, #0
    bl _pthread_jit_write_protect_np

    mov x0, #FN_REGION_START_WORD
    str x0, [x19, #COMP_FN_LEN]
    str xzr, [x19, #COMP_MAIN_LEN]
    str xzr, [x19, #COMP_IS_FN]
    movz x0, #COMP_MAIN_LOCALS_OFF
    add x0, x19, x0
    str x0, [x19, #COMP_SCOPE_PTR]
    str xzr, [x19, #COMP_SCOPE_N]

    // 1. Pre-scan all fn / async fn definitions
    bl .Lprescan_fns

    // 2. Emit main prologue:
    // main ABI: int64_t main_jit(RushTaskGroup *x0_group)
    bl .Lemit_base_prologue
    movz w0, #0xAA00, lsl #16
    movk w0, #0x03F3            // mov x19, x0
    bl .Lemit
    bl .Lcur_word
    mov x24, x0                 // main prologue sub sp placeholder
    movz w0, #0xD100, lsl #16
    movk w0, #0x43FF
    bl .Lemit

    // 3. Compile top-level statements
    mov w25, #TY_INT
.Leval_stmt_loop:
    bl .Lskip_semis
    bl .Lpeek_kind
    cbz w0, .Leval_main_end
    bl .Lparse_stmt
    mov w25, w0
    ldr x1, [x19, #COMP_ERR]
    cbnz x1, .Leval_jit_err
    b .Leval_stmt_loop

.Leval_main_end:
    // If main tail value is TY_FLOAT, move d0 bits -> x0 (fmov x0, d0 = 0x9E660000)
    cmp w25, #TY_FLOAT
    b.ne 1f
    movz w0, #0x9E66, lsl #16
    bl .Lemit
1:
    // Main epilogue
    bl .Lemit_base_epilogue

    // Patch main frame size
    ldr x1, [x19, #COMP_SCOPE_N]
    lsl x1, x1, #3
    add x1, x1, #15
    and x1, x1, #~15
    cmp x1, #16
    b.hs 2f
    mov x1, #16
2:
    movz w0, #0xD100, lsl #16
    movk w0, #0x03FF
    orr w0, w0, w1, lsl #10
    ldr x2, [x19, #COMP_CODE]
    str w0, [x2, x24, lsl #2]

    // 4. Patch all FnReloc entries
    ldr x2, [x19, #COMP_NRELOCS]
    mov x3, #0
3:
    cmp x3, x2
    b.hs 4f
    movz x4, #COMP_RELOCS_OFF
    add x4, x19, x4
    lsl x5, x3, #5
    add x4, x4, x5
    ldr x0, [x4, #RELOC_PATCH_OFF]
    ldr x6, [x4, #RELOC_SPEC_OFF]
    ldr w7, [x4, #RELOC_KIND_OFF]

    movz x8, #COMP_SPECS_OFF
    add x8, x19, x8
    lsl x9, x6, #5
    add x8, x8, x9
    ldr x1, [x8, #FNSPEC_CODE_OFF]

    // RELOC_BL=0 -> patch_word w2=2; RELOC_ADR=1/2 -> patch_word w2=3
    cmp w7, #RELOC_BL
    b.ne 31f
    mov w2, #2
    b 32f
31:
    mov w2, #3
32:
    stp x2, x3, [sp, #-16]!
    bl .Lpatch_word
    ldp x2, x3, [sp], #16
    ldr x2, [x19, #COMP_NRELOCS]
    add x3, x3, #1
    b 3b
4:
    // Switch W^X to RX & flush I-cache
    mov w0, #1
    bl _pthread_jit_write_protect_np
    ldr x0, [x19, #COMP_CODE]
    mov x1, #MAP_JIT_BYTES
    bl _sys_icache_invalidate

    // Optional --disasm
    tst w22, #1
    b.eq .Leval_run

    mov w0, #1
    adrp x1, .Ls_disasm_hdr@PAGE
    add x1, x1, .Ls_disasm_hdr@PAGEOFF
    bl _rush_write_cstr

    mov w0, #1
    adrp x1, .Ls_disasm_main@PAGE
    add x1, x1, .Ls_disasm_main@PAGEOFF
    bl _rush_write_cstr
    ldr x0, [x19, #COMP_CODE]
    ldr x1, [x19, #COMP_MAIN_LEN]
    bl _rush_asm_disasm

    // Also disassemble compiled FnSpecs if any
    ldr x20, [x19, #COMP_NSPECS]
    mov x21, #0
.Ldis_fn_loop:
    cmp x21, x20
    b.hs .Leval_run
    movz x2, #COMP_SPECS_OFF
    add x2, x19, x2
    lsl x3, x21, #5
    add x2, x2, x3
    ldr x24, [x2, #FNSPEC_CODE_OFF]
    ldr x26, [x2, #FNSPEC_END_OFF]
    cmp x26, x24
    b.ls .Ldis_fn_next
    ldr w3, [x2, #FNSPEC_FN_OFF]
    mov w0, #1
    adrp x1, .Ls_disasm_fn@PAGE
    add x1, x1, .Ls_disasm_fn@PAGEOFF
    bl _rush_write_cstr
    cmp w3, #0
    b.lt 5f
    add x4, x19, #COMP_FNS_OFF
    lsl x5, x3, #6
    add x4, x4, x5
    mov w0, #1
    ldr x1, [x4, #FNDEF_PTR_OFF]
    ldr w2, [x4, #FNDEF_LEN_OFF]
    uxtw x2, w2
    bl _rush_write_buf
    b 6f
5:
    mov w0, #1
    mov x1, x21
    bl _rush_write_u64
6:
    mov w0, #1
    adrp x1, .Ls_disasm_fn_end@PAGE
    add x1, x1, .Ls_disasm_fn_end@PAGEOFF
    bl _rush_write_cstr

    ldr x0, [x19, #COMP_CODE]
    add x0, x0, x24, lsl #2
    sub x1, x26, x24
    bl _rush_asm_disasm
.Ldis_fn_next:
    add x21, x21, #1
    b .Ldis_fn_loop

.Leval_run:
    // Record total JIT code bytes: (main_len + (fn_len - FN_REGION_START_WORD)) * 4
    ldr x0, [x19, #COMP_MAIN_LEN]
    ldr x1, [x19, #COMP_FN_LEN]
    sub x1, x1, #FN_REGION_START_WORD
    add x0, x0, x1
    lsl x0, x0, #2
    str x0, [x23, #RES_BYTES_OFF]

    // Execute inside structured RushTaskGroup
    sub sp, sp, #GRP_SIZE
    mov x24, sp                 // group*
    mov x0, x24
    bl _rush_group_init

    mov x0, x24                 // pass group in x0
    ldr x1, [x19, #COMP_CODE]
    blr x1
    mov x26, x0                 // result bits

    mov x0, x24
    bl _rush_group_cancel
    mov x0, x24
    bl _rush_group_drain
    mov x0, x24
    bl _rush_group_free_tasks
    add sp, sp, #GRP_SIZE

    str xzr, [x23, #RES_OK_OFF]
    uxtw x25, w25
    str x25, [x23, #RES_TY_OFF]
    str x26, [x23, #RES_VAL_OFF]
    mov w24, #0                 // return 0
    b .Leval_cleanup_jit

.Leval_jit_err:
    mov w24, #-1

.Leval_cleanup_jit:
    ldr x0, [x19, #COMP_CODE]
    mov x1, #MAP_JIT_BYTES
    bl _munmap
.Leval_cleanup_toks:
    ldr x0, [x19, #COMP_TOKS]
    cbz x0, .Leval_cleanup_comp
    bl _free
.Leval_cleanup_comp:
    mov x0, x19
    bl _free
    mov w0, w24
    b .Leval_ret

.Leval_fail_early:
    mov w0, #-1
.Leval_ret:
    ldp x25, x26, [sp, #64]
    ldp x23, x24, [sp, #48]
    ldp x21, x22, [sp, #32]
    ldp x19, x20, [sp, #16]
    ldp x29, x30, [sp], #80
    ret
