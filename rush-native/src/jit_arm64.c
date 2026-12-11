#include "jit.h"

#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#if RUSH_ARCH_ARM64

#include <libkern/OSCacheControl.h>
#include <pthread.h>
#include <sys/mman.h>

/* ARM64 Register conventions in Rush JIT:
 * x19 = JitCtx*
 * x20 = env_ptr (uint64_t* of captured upvalue cell pointers)
 * x21 = steps_rem (int64_t)
 * x22 = depth_rem (int64_t)
 * x23 = cancel_ptr (const volatile uint8_t*)
 * x24..x27 = pinned uncaptured int/bool locals (or entry tmp out_ret in trampoline)
 * d8..d11   = pinned uncaptured float locals (AAPCS64 callee-saved across C calls!)
 * NEVER touch x18!
 */
enum {
    R_X0 = 0, R_X1 = 1, R_X2 = 2, R_X3 = 3, R_X4 = 4, R_X5 = 5, R_X6 = 6, R_X7 = 7,
    R_X8 = 8, R_X9 = 9, R_X10 = 10, R_X11 = 11, R_X12 = 12, R_X13 = 13, R_X14 = 14, R_X15 = 15,
    R_X16 = 16, R_X17 = 17,
    R_CTX = 19, R_ENV = 20, R_STEPS = 21, R_DEPTH = 22, R_CANCEL = 23,
    R_FP = 29, R_LR = 30, R_SP = 31, R_XZR = 31,
};

enum {
    CC_EQ = 0, CC_NE = 1, CC_MI = 4, CC_VS = 6, CC_LS = 9, CC_GE = 10, CC_LT = 11, CC_GT = 12, CC_LE = 13,
};

typedef enum FixKind {
    FIX_PC = 0,
    FIX_TAIL_ENTRY,
    FIX_SPEC_CALL,
    FIX_TRAP,
    FIX_ERR_EXIT,
    FIX_LOCAL,
} FixKind;

typedef struct Fixup {
    size_t insn_idx;
    uint32_t target;
    FixKind kind;
    uint8_t cond;
    uint8_t reg;
    bool is_cond_branch;
    bool is_cbz;
    bool is_cbnz;
} Fixup;

typedef struct ParKernelDesc {
    uint8_t op_kind; /* 0 = PAR_SUM, 1 = PAR_COUNT, 2 = PAR_FOLD, 3 = FOLD_COMBINE */
    JitType pipeline_seq;
    int32_t fold_spec_id;
    uint32_t sp_s;
    uint32_t sp_e;
    size_t code_word_off;
} ParKernelDesc;

typedef struct A64Asm {
    uint32_t *code;
    size_t len;
    size_t cap;

    Fixup *fixups;
    size_t fix_len;
    size_t fix_cap;

    size_t *spec_offsets; /* word index per spec_id */
    bool *need_spawn_thunk;
    size_t *spawn_thunk_offs;
    size_t spec_count;

    ParKernelDesc *par_descs;
    size_t par_len;
    size_t par_cap;
} A64Asm;

static uint32_t register_par_kernel(A64Asm *a, uint8_t op_kind, JitType seq, int32_t fold_spec_id, uint32_t s, uint32_t e) {
    if (a->par_len == a->par_cap) {
        a->par_cap = a->par_cap ? a->par_cap * 2 : 8;
        a->par_descs = realloc(a->par_descs, a->par_cap * sizeof(ParKernelDesc));
    }
    uint32_t id = (uint32_t)a->par_len;
    a->par_descs[a->par_len++] = (ParKernelDesc){
        .op_kind = op_kind,
        .pipeline_seq = seq,
        .fold_spec_id = fold_spec_id,
        .sp_s = s,
        .sp_e = e,
        .code_word_off = 0,
    };
    return id;
}

static void emit32(A64Asm *a, uint32_t w) {
    if (a->len == a->cap) {
        a->cap = a->cap ? a->cap * 2 : 512;
        a->code = realloc(a->code, a->cap * sizeof(uint32_t));
    }
    a->code[a->len++] = w;
}

static void add_fixup(A64Asm *a, Fixup f) {
    if (a->fix_len == a->fix_cap) {
        a->fix_cap = a->fix_cap ? a->fix_cap * 2 : 64;
        a->fixups = realloc(a->fixups, a->fix_cap * sizeof(Fixup));
    }
    a->fixups[a->fix_len++] = f;
}

/* Basic instructions */
static void e_ret(A64Asm *a) { emit32(a, 0xD65F03C0u); }
static void e_mov(A64Asm *a, int d, int m) { emit32(a, 0xAA0003E0u | ((uint32_t)m << 16) | (uint32_t)d); }
static void e_mvn(A64Asm *a, int d, int m) { emit32(a, 0xAA2003E0u | ((uint32_t)m << 16) | (uint32_t)d); }

static void e_mov_imm64(A64Asm *a, int rd, uint64_t val) {
    emit32(a, 0xD2800000u | ((uint32_t)(val & 0xFFFFu) << 5) | (uint32_t)rd);
    for (int hw = 1; hw < 4; hw++) {
        uint16_t chunk = (uint16_t)((val >> (hw * 16)) & 0xFFFFu);
        if (chunk != 0) {
            emit32(a, 0xF2800000u | ((uint32_t)hw << 21) | ((uint32_t)chunk << 5) | (uint32_t)rd);
        }
    }
}

static void e_movz32(A64Asm *a, int rd, uint16_t imm16, int hw) {
    emit32(a, 0x52800000u | ((uint32_t)hw << 21) | ((uint32_t)imm16 << 5) | (uint32_t)rd);
}

static void e_add_imm(A64Asm *a, int rd, int rn, uint32_t imm) {
    if (imm <= 0xFFFu) {
        emit32(a, 0x91000000u | (imm << 10) | ((uint32_t)rn << 5) | (uint32_t)rd);
    } else {
        e_mov_imm64(a, R_X17, imm);
        emit32(a, 0x8B206000u | ((uint32_t)R_X17 << 16) | ((uint32_t)rn << 5) | (uint32_t)rd);
    }
}

static void e_sub_imm(A64Asm *a, int rd, int rn, uint32_t imm) {
    if (imm <= 0xFFFu) {
        emit32(a, 0xD1000000u | (imm << 10) | ((uint32_t)rn << 5) | (uint32_t)rd);
    } else {
        e_mov_imm64(a, R_X17, imm);
        emit32(a, 0xCB206000u | ((uint32_t)R_X17 << 16) | ((uint32_t)rn << 5) | (uint32_t)rd);
    }
}

static void e_subs_imm(A64Asm *a, int rd, int rn, uint32_t imm12) {
    emit32(a, 0xF1000000u | ((imm12 & 0xFFFu) << 10) | ((uint32_t)rn << 5) | (uint32_t)rd);
}

static void e_add(A64Asm *a, int d, int n, int m) { emit32(a, 0x8B000000u | ((uint32_t)m << 16) | ((uint32_t)n << 5) | (uint32_t)d); }
static void e_adds(A64Asm *a, int d, int n, int m) { emit32(a, 0xAB000000u | ((uint32_t)m << 16) | ((uint32_t)n << 5) | (uint32_t)d); }
static void e_subs(A64Asm *a, int d, int n, int m) { emit32(a, 0xEB000000u | ((uint32_t)m << 16) | ((uint32_t)n << 5) | (uint32_t)d); }
static void e_cmp(A64Asm *a, int n, int m) { e_subs(a, R_XZR, n, m); }

static void e_mul(A64Asm *a, int d, int n, int m) { emit32(a, 0x9B007C00u | ((uint32_t)m << 16) | ((uint32_t)n << 5) | (uint32_t)d); }
static void e_smulh(A64Asm *a, int d, int n, int m) { emit32(a, 0x9B407C00u | ((uint32_t)m << 16) | ((uint32_t)n << 5) | (uint32_t)d); }
static void e_msub(A64Asm *a, int d, int n, int m, int xa) { emit32(a, 0x9B008000u | ((uint32_t)m << 16) | ((uint32_t)xa << 10) | ((uint32_t)n << 5) | (uint32_t)d); }
static void e_sdiv(A64Asm *a, int d, int n, int m) { emit32(a, 0x9AC00C00u | ((uint32_t)m << 16) | ((uint32_t)n << 5) | (uint32_t)d); }
static void e_cmp_asr63(A64Asm *a, int n, int m) { emit32(a, 0xEB80FC1Fu | ((uint32_t)m << 16) | ((uint32_t)n << 5)); }

static void e_and(A64Asm *a, int d, int n, int m) { emit32(a, 0x8A000000u | ((uint32_t)m << 16) | ((uint32_t)n << 5) | (uint32_t)d); }
static void e_orr(A64Asm *a, int d, int n, int m) { emit32(a, 0xAA000000u | ((uint32_t)m << 16) | ((uint32_t)n << 5) | (uint32_t)d); }
static void e_eor(A64Asm *a, int d, int n, int m) { emit32(a, 0xCA000000u | ((uint32_t)m << 16) | ((uint32_t)n << 5) | (uint32_t)d); }
static void e_lslv(A64Asm *a, int d, int n, int m) { emit32(a, 0x9AC02000u | ((uint32_t)m << 16) | ((uint32_t)n << 5) | (uint32_t)d); }
static void e_asrv(A64Asm *a, int d, int n, int m) { emit32(a, 0x9AC02800u | ((uint32_t)m << 16) | ((uint32_t)n << 5) | (uint32_t)d); }
static void e_clz(A64Asm *a, int d, int n) { emit32(a, 0xDAC01000u | ((uint32_t)n << 5) | (uint32_t)d); }
static void e_rbit(A64Asm *a, int d, int n) { emit32(a, 0xDAC00000u | ((uint32_t)n << 5) | (uint32_t)d); }
static void e_cset(A64Asm *a, int d, int cond) { emit32(a, 0x9A9F07E0u | ((uint32_t)(cond ^ 1) << 12) | (uint32_t)d); }

static void e_ldarb_w(A64Asm *a, int rt, int rn) { emit32(a, 0x08DFFC00u | ((uint32_t)rn << 5) | (uint32_t)rt); }
static void e_ldrb_w(A64Asm *a, int rt, int rn) { emit32(a, 0x39400000u | ((uint32_t)rn << 5) | (uint32_t)rt); }

static void e_ldr_x(A64Asm *a, int rt, int rn, uint32_t byte_off) {
    if ((byte_off & 7u) == 0 && (byte_off >> 3) <= 0xFFFu) {
        emit32(a, 0xF9400000u | (((byte_off >> 3) & 0xFFFu) << 10) | ((uint32_t)rn << 5) | (uint32_t)rt);
    } else {
        e_mov_imm64(a, R_X17, byte_off);
        e_add(a, R_X17, rn, R_X17);
        emit32(a, 0xF9400000u | ((uint32_t)R_X17 << 5) | (uint32_t)rt);
    }
}

static void e_str_x(A64Asm *a, int rt, int rn, uint32_t byte_off) {
    if ((byte_off & 7u) == 0 && (byte_off >> 3) <= 0xFFFu) {
        emit32(a, 0xF9000000u | (((byte_off >> 3) & 0xFFFu) << 10) | ((uint32_t)rn << 5) | (uint32_t)rt);
    } else {
        e_mov_imm64(a, R_X17, byte_off);
        e_add(a, R_X17, rn, R_X17);
        emit32(a, 0xF9000000u | ((uint32_t)R_X17 << 5) | (uint32_t)rt);
    }
}

static void e_ldr_w(A64Asm *a, int rt, int rn, uint32_t byte_off) {
    emit32(a, 0xB9400000u | (((byte_off >> 2) & 0xFFFu) << 10) | ((uint32_t)rn << 5) | (uint32_t)rt);
}

static void e_str_w(A64Asm *a, int rt, int rn, uint32_t byte_off) {
    emit32(a, 0xB9000000u | (((byte_off >> 2) & 0xFFFu) << 10) | ((uint32_t)rn << 5) | (uint32_t)rt);
}

static void e_ldr_d(A64Asm *a, int rt, int rn, uint32_t byte_off) {
    if ((byte_off & 7u) == 0 && (byte_off >> 3) <= 0xFFFu) {
        emit32(a, 0xFD400000u | (((byte_off >> 3) & 0xFFFu) << 10) | ((uint32_t)rn << 5) | (uint32_t)rt);
    } else {
        e_mov_imm64(a, R_X17, byte_off);
        e_add(a, R_X17, rn, R_X17);
        emit32(a, 0xFD400000u | ((uint32_t)R_X17 << 5) | (uint32_t)rt);
    }
}

static void e_str_d(A64Asm *a, int rt, int rn, uint32_t byte_off) {
    if ((byte_off & 7u) == 0 && (byte_off >> 3) <= 0xFFFu) {
        emit32(a, 0xFD000000u | (((byte_off >> 3) & 0xFFFu) << 10) | ((uint32_t)rn << 5) | (uint32_t)rt);
    } else {
        e_mov_imm64(a, R_X17, byte_off);
        e_add(a, R_X17, rn, R_X17);
        emit32(a, 0xFD000000u | ((uint32_t)R_X17 << 5) | (uint32_t)rt);
    }
}

static void e_ldr_q(A64Asm *a, int rt, int rn, uint32_t byte_off) {
    if ((byte_off & 15u) == 0 && (byte_off >> 4) <= 0xFFFu) {
        emit32(a, 0x3DC00000u | (((byte_off >> 4) & 0xFFFu) << 10) | ((uint32_t)rn << 5) | (uint32_t)rt);
    } else {
        e_mov_imm64(a, R_X17, byte_off);
        e_add(a, R_X17, rn, R_X17);
        emit32(a, 0x3DC00000u | ((uint32_t)R_X17 << 5) | (uint32_t)rt);
    }
}

static void e_str_q(A64Asm *a, int rt, int rn, uint32_t byte_off) {
    if ((byte_off & 15u) == 0 && (byte_off >> 4) <= 0xFFFu) {
        emit32(a, 0x3D800000u | (((byte_off >> 4) & 0xFFFu) << 10) | ((uint32_t)rn << 5) | (uint32_t)rt);
    } else {
        e_mov_imm64(a, R_X17, byte_off);
        e_add(a, R_X17, rn, R_X17);
        emit32(a, 0x3D800000u | ((uint32_t)R_X17 << 5) | (uint32_t)rt);
    }
}

static void e_stp_x_off(A64Asm *a, int rt1, int rt2, int rn, int32_t byte_off) {
    int32_t imm7 = (byte_off >> 3) & 0x7F;
    emit32(a, 0xA9000000u | ((uint32_t)imm7 << 15) | ((uint32_t)rt2 << 10) | ((uint32_t)rn << 5) | (uint32_t)rt1);
}

static void e_ldp_x_off(A64Asm *a, int rt1, int rt2, int rn, int32_t byte_off) {
    int32_t imm7 = (byte_off >> 3) & 0x7F;
    emit32(a, 0xA9400000u | ((uint32_t)imm7 << 15) | ((uint32_t)rt2 << 10) | ((uint32_t)rn << 5) | (uint32_t)rt1);
}

static void e_stp_d_off(A64Asm *a, int dt1, int dt2, int rn, int32_t byte_off) {
    int32_t imm7 = (byte_off >> 3) & 0x7F;
    emit32(a, 0x6D000000u | ((uint32_t)imm7 << 15) | ((uint32_t)dt2 << 10) | ((uint32_t)rn << 5) | (uint32_t)dt1);
}

static void e_ldp_d_off(A64Asm *a, int dt1, int dt2, int rn, int32_t byte_off) {
    int32_t imm7 = (byte_off >> 3) & 0x7F;
    emit32(a, 0x6D400000u | ((uint32_t)imm7 << 15) | ((uint32_t)dt2 << 10) | ((uint32_t)rn << 5) | (uint32_t)dt1);
}

/* Scalar FP & NEON 2D */
static void e_fmov_dx(A64Asm *a, int dd, int rn) { emit32(a, 0x9E670000u | ((uint32_t)rn << 5) | (uint32_t)dd); }
static void e_fmov_dd(A64Asm *a, int dd, int dn) { emit32(a, 0x1E604000u | ((uint32_t)dn << 5) | (uint32_t)dd); }
static void e_fmov_dconst(A64Asm *a, int dd, double val) {
    uint64_t bits;
    memcpy(&bits, &val, sizeof(bits));
    if (bits == 0) {
        e_fmov_dx(a, dd, R_XZR);
    } else {
        e_mov_imm64(a, R_X16, bits);
        e_fmov_dx(a, dd, R_X16);
    }
}
static void e_scvtf(A64Asm *a, int dd, int xn) { emit32(a, 0x9E620000u | ((uint32_t)xn << 5) | (uint32_t)dd); }
static void e_fcvtzs(A64Asm *a, int xd, int dn) { emit32(a, 0x9E780000u | ((uint32_t)dn << 5) | (uint32_t)xd); }
static void e_fadd(A64Asm *a, int d, int n, int m) { emit32(a, 0x1E602800u | ((uint32_t)m << 16) | ((uint32_t)n << 5) | (uint32_t)d); }
static void e_fsub(A64Asm *a, int d, int n, int m) { emit32(a, 0x1E603800u | ((uint32_t)m << 16) | ((uint32_t)n << 5) | (uint32_t)d); }
static void e_fmul(A64Asm *a, int d, int n, int m) { emit32(a, 0x1E600800u | ((uint32_t)m << 16) | ((uint32_t)n << 5) | (uint32_t)d); }
static void e_fdiv(A64Asm *a, int d, int n, int m) { emit32(a, 0x1E601800u | ((uint32_t)m << 16) | ((uint32_t)n << 5) | (uint32_t)d); }
static void e_fmadd(A64Asm *a, int d, int n, int m, int da) { emit32(a, 0x1F400000u | ((uint32_t)m << 16) | ((uint32_t)da << 10) | ((uint32_t)n << 5) | (uint32_t)d); }
static void e_fnmsub(A64Asm *a, int d, int n, int m, int da) { emit32(a, 0x1F608000u | ((uint32_t)m << 16) | ((uint32_t)da << 10) | ((uint32_t)n << 5) | (uint32_t)d); }
static void e_fsqrt(A64Asm *a, int d, int n) { emit32(a, 0x1E61C000u | ((uint32_t)n << 5) | (uint32_t)d); }
static void e_fabs(A64Asm *a, int d, int n) { emit32(a, 0x1E60C000u | ((uint32_t)n << 5) | (uint32_t)d); }
static void e_fneg(A64Asm *a, int d, int n) { emit32(a, 0x1E614000u | ((uint32_t)n << 5) | (uint32_t)d); }
static void e_frinta(A64Asm *a, int d, int n) { emit32(a, 0x1E664000u | ((uint32_t)n << 5) | (uint32_t)d); }
static void e_frintm(A64Asm *a, int d, int n) { emit32(a, 0x1E654000u | ((uint32_t)n << 5) | (uint32_t)d); }
static void e_frintp(A64Asm *a, int d, int n) { emit32(a, 0x1E64C000u | ((uint32_t)n << 5) | (uint32_t)d); }
static void e_fminnm(A64Asm *a, int d, int n, int m) { emit32(a, 0x1E607800u | ((uint32_t)m << 16) | ((uint32_t)n << 5) | (uint32_t)d); }
static void e_fmaxnm(A64Asm *a, int d, int n, int m) { emit32(a, 0x1E606800u | ((uint32_t)m << 16) | ((uint32_t)n << 5) | (uint32_t)d); }
static void e_fcmp(A64Asm *a, int n, int m) { emit32(a, 0x1E602000u | ((uint32_t)m << 16) | ((uint32_t)n << 5)); }
static void e_fcmp_zero(A64Asm *a, int n) { emit32(a, 0x1E602008u | ((uint32_t)n << 5)); }

/* NEON 2D */
static void e_fadd_2d(A64Asm *a, int d, int n, int m) { emit32(a, 0x4E60D400u | ((uint32_t)m << 16) | ((uint32_t)n << 5) | (uint32_t)d); }
static void e_fsub_2d(A64Asm *a, int d, int n, int m) { emit32(a, 0x4EE0D400u | ((uint32_t)m << 16) | ((uint32_t)n << 5) | (uint32_t)d); }
static void e_fmul_2d(A64Asm *a, int d, int n, int m) { emit32(a, 0x6E60DC00u | ((uint32_t)m << 16) | ((uint32_t)n << 5) | (uint32_t)d); }
static void e_fdiv_2d(A64Asm *a, int d, int n, int m) { emit32(a, 0x6E60FC00u | ((uint32_t)m << 16) | ((uint32_t)n << 5) | (uint32_t)d); }
static void e_fmla_2d(A64Asm *a, int d, int n, int m) { emit32(a, 0x4E60CC00u | ((uint32_t)m << 16) | ((uint32_t)n << 5) | (uint32_t)d); }
static void e_faddp_d(A64Asm *a, int dd, int vn) { emit32(a, 0x7E70D800u | ((uint32_t)vn << 5) | (uint32_t)dd); }
static void e_fneg_2d(A64Asm *a, int d, int n) { emit32(a, 0x6EE0F800u | ((uint32_t)n << 5) | (uint32_t)d); }
static void e_dup_2d0(A64Asm *a, int d, int n) { emit32(a, 0x4E080400u | ((uint32_t)n << 5) | (uint32_t)d); }

static void e_call_ptr(A64Asm *a, const void *fn_ptr) {
    e_mov_imm64(a, R_X16, (uint64_t)(uintptr_t)fn_ptr);
    emit32(a, 0xD63F0200u); /* BLR x16 */
}

/* Branch helpers */
static void e_b_fix(A64Asm *a, FixKind kind, uint32_t target) {
    add_fixup(a, (Fixup){.insn_idx = a->len, .target = target, .kind = kind});
    emit32(a, 0x14000000u);
}

static void e_bl_spec(A64Asm *a, uint32_t spec_id) {
    add_fixup(a, (Fixup){.insn_idx = a->len, .target = spec_id, .kind = FIX_SPEC_CALL});
    emit32(a, 0x94000000u);
}

static void e_bcond_fix(A64Asm *a, uint8_t cond, FixKind kind, uint32_t target) {
    add_fixup(a, (Fixup){.insn_idx = a->len, .target = target, .kind = kind, .cond = cond, .is_cond_branch = true});
    emit32(a, 0x54000000u | (cond & 0xFu));
}

static void e_cbnz_fix(A64Asm *a, int reg, FixKind kind, uint32_t target) {
    add_fixup(a, (Fixup){.insn_idx = a->len, .target = target, .kind = kind, .reg = (uint8_t)reg, .is_cbnz = true});
    emit32(a, 0xB5000000u | (uint32_t)reg);
}

static void e_cbz_fix(A64Asm *a, int reg, FixKind kind, uint32_t target) {
    add_fixup(a, (Fixup){.insn_idx = a->len, .target = target, .kind = kind, .reg = (uint8_t)reg, .is_cbz = true});
    emit32(a, 0xB4000000u | (uint32_t)reg);
}

/* Per-function frame mapping & codegen */
typedef struct FnFrame {
    const JitProgramPlan *plan;
    const JitFuncSpec *spec;
    A64Asm *a;

    int8_t pin_gp[JIT_MAX_LOCALS]; /* 24..27 or -1 */
    int8_t pin_fp[JIT_MAX_LOCALS]; /* 8..11 or -1 */
    uint32_t local_off[JIT_MAX_LOCALS];
    uint32_t cap_off[JIT_MAX_LOCALS];
    uint32_t stack_base_off;
    uint32_t stack_stride;
    uint32_t pipe_tmp_off;
    uint32_t frame_bytes;

    size_t *pc_offs;
    size_t local_labels[64];
    size_t trap_off;
    size_t err_exit_off;
    size_t tail_entry_off;
} FnFrame;

static void patch_local_fixups(A64Asm *a, FnFrame *ff, size_t fix_start) {
    for (size_t i = fix_start; i < a->fix_len; i++) {
        Fixup *f = &a->fixups[i];
        size_t dst = 0;
        if (f->kind == FIX_PC) dst = ff->pc_offs[f->target];
        else if (f->kind == FIX_TAIL_ENTRY) dst = ff->tail_entry_off;
        else if (f->kind == FIX_TRAP) dst = ff->trap_off;
        else if (f->kind == FIX_ERR_EXIT) dst = ff->err_exit_off;
        else if (f->kind == FIX_LOCAL) dst = ff->local_labels[f->target];
        else continue;

        int64_t diff = (int64_t)dst - (int64_t)f->insn_idx;
        if (f->is_cond_branch) {
            a->code[f->insn_idx] = 0x54000000u | (((uint32_t)diff & 0x7FFFFu) << 5) | (f->cond & 0xFu);
        } else if (f->is_cbz) {
            a->code[f->insn_idx] = 0xB4000000u | (((uint32_t)diff & 0x7FFFFu) << 5) | f->reg;
        } else if (f->is_cbnz) {
            a->code[f->insn_idx] = 0xB5000000u | (((uint32_t)diff & 0x7FFFFu) << 5) | f->reg;
        } else {
            a->code[f->insn_idx] = 0x14000000u | ((uint32_t)diff & 0x3FFFFFFu);
        }
        f->kind = (FixKind)255; /* done */
    }
}

static uint32_t stack_slot_off(const FnFrame *ff, size_t stack_idx, size_t lane) {
    return ff->stack_base_off + (uint32_t)(stack_idx * ff->stack_stride + lane * 8u);
}

static void emit_trap_jump(FnFrame *ff, uint32_t err_code, uint32_t s, uint32_t e) {
    e_movz32(ff->a, R_X9, (uint16_t)err_code, 0);
    e_movz32(ff->a, R_X10, (uint16_t)(s & 0xFFFFu), 0);
    if (s >> 16) emit32(ff->a, 0x72A00000u | (((s >> 16) & 0xFFFFu) << 5) | R_X10);
    e_movz32(ff->a, R_X11, (uint16_t)(e & 0xFFFFu), 0);
    if (e >> 16) emit32(ff->a, 0x72A00000u | (((e >> 16) & 0xFFFFu) << 5) | R_X11);
    e_b_fix(ff->a, FIX_TRAP, 0);
}

static void emit_check_ctx_err(FnFrame *ff) {
    e_ldr_w(ff->a, R_X16, R_CTX, (uint32_t)offsetof(JitCtx, error_code));
    e_cbnz_fix(ff->a, R_X16, FIX_ERR_EXIT, 0);
}

static void emit_cancel_check(FnFrame *ff, uint32_t s, uint32_t e, bool periodic) {
    if (periodic) {
        e_ldrb_w(ff->a, R_X16, R_CANCEL);
    } else {
        e_ldarb_w(ff->a, R_X16, R_CANCEL);
    }
    size_t br = ff->a->len;
    emit32(ff->a, 0x34000000u | R_X16); /* CBZ w16, skip */
    emit_trap_jump(ff, JIT_ERR_CANCEL, s, e);
    size_t here = ff->a->len;
    ff->a->code[br] = 0x34000000u | (((uint32_t)(here - br) & 0x7FFFFu) << 5) | R_X16;
}

static void emit_fuel_charge(FnFrame *ff, uint32_t cost, uint32_t s, uint32_t e) {
    e_subs_imm(ff->a, R_STEPS, R_STEPS, cost);
    size_t br = ff->a->len;
    emit32(ff->a, 0x54000000u | CC_GE); /* B.GE skip */
    emit_trap_jump(ff, JIT_ERR_FUEL, s, e);
    size_t here = ff->a->len;
    ff->a->code[br] = 0x54000000u | (((uint32_t)(here - br) & 0x7FFFFu) << 5) | CC_GE;
}

static void emit_alloc_cells(FnFrame *ff, uint32_t count, int dst_reg) {
    /* Fast inline bump on JitCtx::upval_bump (offset 80), upval_cap (88), upval_cells (72) */
    e_ldr_x(ff->a, R_X9, R_CTX, (uint32_t)offsetof(JitCtx, upval_bump));
    e_ldr_x(ff->a, R_X10, R_CTX, (uint32_t)offsetof(JitCtx, upval_cap));
    e_add_imm(ff->a, R_X11, R_X9, count);
    e_cmp(ff->a, R_X11, R_X10);
    size_t br_slow = ff->a->len;
    emit32(ff->a, 0x54000000u | CC_GT); /* B.GT slow */

    e_ldr_x(ff->a, R_X12, R_CTX, (uint32_t)offsetof(JitCtx, upval_cells));
    e_str_x(ff->a, R_X11, R_CTX, (uint32_t)offsetof(JitCtx, upval_bump));
    /* dst = x12 + (x9 << 3) */
    emit32(ff->a, 0x8B090D80u | (uint32_t)dst_reg); /* ADD Xd, x12, x9, LSL #3 */
    size_t br_done = ff->a->len;
    emit32(ff->a, 0x14000000u);

    size_t slow_off = ff->a->len;
    ff->a->code[br_slow] = 0x54000000u | (((uint32_t)(slow_off - br_slow) & 0x7FFFFu) << 5) | CC_GT;
    e_mov(ff->a, R_X0, R_CTX);
    e_movz32(ff->a, R_X1, (uint16_t)count, 0);
    e_call_ptr(ff->a, (const void *)rush_jit_alloc_cells);
    if (dst_reg != R_X0) e_mov(ff->a, dst_reg, R_X0);
    emit_check_ctx_err(ff);

    size_t done_off = ff->a->len;
    ff->a->code[br_done] = 0x14000000u | ((uint32_t)(done_off - br_done) & 0x3FFFFFFu);
}

static void emit_load_scalar_gp(FnFrame *ff, uint32_t stack_idx, int xreg) {
    e_ldr_x(ff->a, xreg, R_SP, stack_slot_off(ff, stack_idx, 0));
}

static void emit_store_scalar_gp(FnFrame *ff, uint32_t stack_idx, int xreg) {
    e_str_x(ff->a, xreg, R_SP, stack_slot_off(ff, stack_idx, 0));
}

static void emit_load_f64(FnFrame *ff, uint32_t stack_idx, int dreg) {
    e_ldr_d(ff->a, dreg, R_SP, stack_slot_off(ff, stack_idx, 0));
}

static void emit_store_f64(FnFrame *ff, uint32_t stack_idx, int dreg) {
    e_str_d(ff->a, dreg, R_SP, stack_slot_off(ff, stack_idx, 0));
}

static void emit_load_local_gp(FnFrame *ff, uint16_t slot, int xreg) {
    if (ff->spec->captured_locals[slot]) {
        e_ldr_x(ff->a, R_X16, R_SP, ff->cap_off[slot]);
        e_ldr_x(ff->a, xreg, R_X16, 0);
    } else if (ff->pin_gp[slot] >= 0) {
        if (xreg != ff->pin_gp[slot]) e_mov(ff->a, xreg, ff->pin_gp[slot]);
    } else {
        e_ldr_x(ff->a, xreg, R_SP, ff->local_off[slot]);
    }
}

static void emit_store_local_gp(FnFrame *ff, uint16_t slot, int xreg) {
    if (ff->spec->captured_locals[slot]) {
        e_ldr_x(ff->a, R_X16, R_SP, ff->cap_off[slot]);
        e_str_x(ff->a, xreg, R_X16, 0);
    } else if (ff->pin_gp[slot] >= 0) {
        if (xreg != ff->pin_gp[slot]) e_mov(ff->a, ff->pin_gp[slot], xreg);
    } else {
        e_str_x(ff->a, xreg, R_SP, ff->local_off[slot]);
    }
}

static void emit_load_local_f64(FnFrame *ff, uint16_t slot, int dreg) {
    if (ff->spec->captured_locals[slot]) {
        e_ldr_x(ff->a, R_X16, R_SP, ff->cap_off[slot]);
        e_ldr_d(ff->a, dreg, R_X16, 0);
    } else if (ff->pin_fp[slot] >= 0) {
        if (dreg != ff->pin_fp[slot]) e_fmov_dd(ff->a, dreg, ff->pin_fp[slot]);
    } else {
        e_ldr_d(ff->a, dreg, R_SP, ff->local_off[slot]);
    }
}

static void emit_store_local_f64(FnFrame *ff, uint16_t slot, int dreg) {
    if (ff->spec->captured_locals[slot]) {
        e_ldr_x(ff->a, R_X16, R_SP, ff->cap_off[slot]);
        e_str_d(ff->a, dreg, R_X16, 0);
    } else if (ff->pin_fp[slot] >= 0) {
        if (dreg != ff->pin_fp[slot]) e_fmov_dd(ff->a, ff->pin_fp[slot], dreg);
    } else {
        e_str_d(ff->a, dreg, R_SP, ff->local_off[slot]);
    }
}

static void emit_load_to_stack_from_local(FnFrame *ff, uint16_t slot, size_t dst_stack, JitType ty) {
    size_t nslots = rush_jit_type_slots(ff->plan, ty);
    if (ty.kind == JIT_FLOAT) {
        emit_load_local_f64(ff, slot, 0);
        emit_store_f64(ff, dst_stack, 0);
        return;
    }
    if (nslots == 1 && !ff->spec->captured_locals[slot] && ff->pin_gp[slot] >= 0) {
        emit_store_scalar_gp(ff, dst_stack, ff->pin_gp[slot]);
        return;
    }
    if (nslots == 1) {
        emit_load_local_gp(ff, slot, R_X9);
        emit_store_scalar_gp(ff, dst_stack, R_X9);
        return;
    }
    for (size_t i = 0; i < nslots; i++) {
        e_ldr_x(ff->a, R_X9, R_SP, ff->local_off[slot] + (uint32_t)(i * 8u));
        e_str_x(ff->a, R_X9, R_SP, stack_slot_off(ff, dst_stack, i));
    }
}

static void emit_store_stack_to_local(FnFrame *ff, size_t src_stack, uint16_t slot, JitType ty) {
    size_t nslots = rush_jit_type_slots(ff->plan, ty);
    if (ty.kind == JIT_FLOAT) {
        emit_load_f64(ff, src_stack, 0);
        emit_store_local_f64(ff, slot, 0);
        return;
    }
    if (nslots == 1) {
        emit_load_scalar_gp(ff, src_stack, R_X9);
        emit_store_local_gp(ff, slot, R_X9);
        return;
    }
    for (size_t i = 0; i < nslots; i++) {
        e_ldr_x(ff->a, R_X9, R_SP, stack_slot_off(ff, src_stack, i));
        e_str_x(ff->a, R_X9, R_SP, ff->local_off[slot] + (uint32_t)(i * 8u));
    }
}

/* Pass typed call args into internal JIT calling convention (`x0=env`, `x1..` for int/ptr, `d0..` for float/vec) */
static bool emit_pack_call_args(
    FnFrame *ff,
    size_t stack_base,
    size_t argc,
    const JitType *arg_types,
    const JitFuncSpec *target_spec,
    int env_reg
) {
    int next_gp = 1;
    int next_fp = 0;
    for (size_t i = 0; i < argc; i++) {
        JitType t = target_spec ? target_spec->arg_types[i] : arg_types[i];
        size_t slots = rush_jit_type_slots(ff->plan, t);
        if (t.kind == JIT_FLOAT) {
            if (next_fp >= 8) return false;
            emit_load_f64(ff, stack_base + i, next_fp++);
        } else if (t.kind == JIT_VEC2 || t.kind == JIT_VEC3 || t.kind == JIT_VEC4) {
            if (next_fp + (int)slots > 8) return false;
            for (size_t lane = 0; lane < slots; lane++) {
                e_ldr_d(ff->a, next_fp++, R_SP, stack_slot_off(ff, stack_base + i, lane));
            }
        } else if (slots == 1) {
            if (next_gp >= 8) return false;
            emit_load_scalar_gp(ff, stack_base + i, next_gp++);
        } else {
            return false;
        }
    }
    if (env_reg >= 0 && env_reg != R_X0) {
        e_mov(ff->a, R_X0, env_reg);
    }
    return true;
}

static void emit_unpack_ret(FnFrame *ff, size_t dst_stack, JitType ret_ty) {
    if (ret_ty.kind == JIT_FLOAT) {
        emit_store_f64(ff, dst_stack, 0);
    } else if (ret_ty.kind == JIT_VEC2 || ret_ty.kind == JIT_VEC3 || ret_ty.kind == JIT_VEC4) {
        size_t n = rush_jit_type_slots(ff->plan, ret_ty);
        for (size_t i = 0; i < n; i++) {
            e_str_d(ff->a, (int)i, R_SP, stack_slot_off(ff, dst_stack, i));
        }
    } else if (ret_ty.kind != JIT_VOID) {
        emit_store_scalar_gp(ff, dst_stack, R_X0);
    }
}

static void emit_inline_f64_mod(FnFrame *ff, size_t l_idx, size_t r_idx, size_t dst_idx, uint32_t s, uint32_t e) {
    /* Fast path for exact integer floats <= 2^53-1 using FCVTZS + SDIV + MSUB! */
    emit_load_f64(ff, r_idx, 1); /* d1 = b */
    e_fcmp_zero(ff->a, 1);
    e_bcond_fix(ff->a, CC_EQ, FIX_LOCAL, 0); /* trap div zero if 0 */
    size_t br_nz = ff->a->len - 1;
    (void)br_nz;

    emit_load_f64(ff, l_idx, 0); /* d0 = a */
    e_fabs(ff->a, 2, 0);
    e_fabs(ff->a, 3, 1);
    e_fmov_dconst(ff->a, 4, 9007199254740991.0);
    e_fcmp(ff->a, 2, 4);
    size_t br_s1 = ff->a->len; emit32(ff->a, 0x54000000u | CC_GT);
    e_fcmp(ff->a, 3, 4);
    size_t br_s2 = ff->a->len; emit32(ff->a, 0x54000000u | CC_GT);

    e_fcvtzs(ff->a, R_X9, 0);
    e_scvtf(ff->a, 2, R_X9);
    e_fcmp(ff->a, 0, 2);
    size_t br_s3 = ff->a->len; emit32(ff->a, 0x54000000u | CC_NE);

    e_fcvtzs(ff->a, R_X10, 1);
    e_scvtf(ff->a, 3, R_X10);
    e_fcmp(ff->a, 1, 3);
    size_t br_s4 = ff->a->len; emit32(ff->a, 0x54000000u | CC_NE);

    e_sdiv(ff->a, R_X11, R_X9, R_X10);
    e_msub(ff->a, R_X11, R_X11, R_X10, R_X9);
    e_scvtf(ff->a, 0, R_X11);
    size_t br_done1 = ff->a->len; emit32(ff->a, 0x14000000u);

    /* trap div zero */
    size_t l_dz = ff->a->len;
    ff->local_labels[0] = l_dz;
    emit_trap_jump(ff, JIT_ERR_DIV_ZERO, s, e);

    /* slow fmod fallback */
    size_t l_slow = ff->a->len;
    ff->a->code[br_s1] = 0x54000000u | (((uint32_t)(l_slow - br_s1) & 0x7FFFFu) << 5) | CC_GT;
    ff->a->code[br_s2] = 0x54000000u | (((uint32_t)(l_slow - br_s2) & 0x7FFFFu) << 5) | CC_GT;
    ff->a->code[br_s3] = 0x54000000u | (((uint32_t)(l_slow - br_s3) & 0x7FFFFu) << 5) | CC_NE;
    ff->a->code[br_s4] = 0x54000000u | (((uint32_t)(l_slow - br_s4) & 0x7FFFFu) << 5) | CC_NE;
    e_call_ptr(ff->a, (const void *)rush_jit_fmod);

    size_t l_done = ff->a->len;
    ff->a->code[br_done1] = 0x14000000u | ((uint32_t)(l_done - br_done1) & 0x3FFFFFFu);
    emit_store_f64(ff, dst_idx, 0);
}

static bool emit_compile_fn(A64Asm *a, const JitProgramPlan *plan, const JitFuncSpec *sp, size_t *out_start, size_t *out_size) {
    size_t fn_start = a->len;
    size_t fix_start = a->fix_len;
    const RushChunk *chunk = sp->chunk;

    FnFrame ff = {.plan = plan, .spec = sp, .a = a};
    ff.pc_offs = calloc(chunk->code_len ? chunk->code_len + 1 : 2, sizeof(size_t));

    /* Determine pinned registers + frame layout */
    int gp_pin_next = 24;
    int fp_pin_next = 8;
    uint32_t cur_off = 32; /* minimal 32B: [fp, lr, env, x24] */

    for (size_t i = 0; i < JIT_MAX_LOCALS; i++) {
        ff.pin_gp[i] = -1;
        ff.pin_fp[i] = -1;
    }

    size_t max_stack_slots = 4; /* at least 32B for vec4 */
    size_t max_stack_depth = 1;
    bool needs_pipe_tmp = false;
    for (size_t pc = 0; pc < chunk->code_len; pc++) {
        if (!sp->states[pc].reachable) continue;
        if (sp->states[pc].stack_len + 2 > max_stack_depth) {
            max_stack_depth = sp->states[pc].stack_len + 2;
        }
        uint8_t op = chunk->code[pc].op;
        JitResolvedKind rk = sp->resolved[pc].kind;
        if (op == OP_BUILD_STRUCT || op == OP_GET_FIELD || op == OP_AWAIT ||
            rk == JIT_RES_SPAWN ||
            rk == JIT_RES_PIPELINE_FOLD || rk == JIT_RES_PIPELINE_SUM || rk == JIT_RES_PIPELINE_COUNT ||
            rk == JIT_RES_PAR_FOLD || rk == JIT_RES_PAR_SUM || rk == JIT_RES_PAR_COUNT) {
            needs_pipe_tmp = true;
        }
        for (size_t j = 0; j < sp->states[pc].stack_len; j++) {
            size_t sl = rush_jit_type_slots(plan, sp->states[pc].stack[j]);
            if (sl > max_stack_slots) max_stack_slots = sl;
        }
    }
    if (max_stack_depth > JIT_MAX_STACK) max_stack_depth = JIT_MAX_STACK;

    /* Find concrete type of every local across all reachable states */
    JitType local_tys[JIT_MAX_LOCALS];
    memset(local_tys, 0, sizeof(local_tys));
    for (size_t i = 0; i < sp->arg_count; i++) local_tys[i] = sp->arg_types[i];
    for (size_t pc = 0; pc < chunk->code_len; pc++) {
        if (!sp->states[pc].reachable) continue;
        for (uint16_t l = 0; l < chunk->local_count; l++) {
            if (sp->states[pc].local_init[l] && local_tys[l].kind == JIT_VOID) {
                local_tys[l] = sp->states[pc].locals[l];
            }
        }
    }

    for (uint16_t l = 0; l < chunk->local_count; l++) {
        if (!sp->captured_locals[l]) {
            if ((local_tys[l].kind == JIT_INT || local_tys[l].kind == JIT_BOOL) && gp_pin_next <= 27) {
                ff.pin_gp[l] = (int8_t)(gp_pin_next++);
            } else if (local_tys[l].kind == JIT_FLOAT && fp_pin_next <= 11) {
                ff.pin_fp[l] = (int8_t)(fp_pin_next++);
            }
        }
    }

    bool save_gp_hi = (gp_pin_next > 25);
    bool save_fp_lo = (fp_pin_next > 8);
    bool save_fp_hi = (fp_pin_next > 10);
    int32_t save_gp_hi_off = 0, save_fp_lo_off = 0, save_fp_hi_off = 0;
    if (save_gp_hi) { save_gp_hi_off = (int32_t)cur_off; cur_off += 32; }
    if (save_fp_lo) { save_fp_lo_off = (int32_t)cur_off; cur_off += 16; }
    if (save_fp_hi) { save_fp_hi_off = (int32_t)cur_off; cur_off += 16; }

    for (uint16_t l = 0; l < chunk->local_count; l++) {
        if (sp->captured_locals[l]) {
            ff.cap_off[l] = cur_off;
            cur_off += 8;
        } else if (ff.pin_gp[l] < 0 && ff.pin_fp[l] < 0) {
            size_t slots = rush_jit_type_slots(plan, local_tys[l]);
            if (slots == 0) slots = 1;
            ff.local_off[l] = cur_off;
            cur_off += (uint32_t)(slots * 8u);
        }
    }

    cur_off = (cur_off + 15u) & ~15u;
    ff.stack_base_off = cur_off;
    ff.stack_stride = (uint32_t)(((max_stack_slots * 8u) + 15u) & ~15u);
    cur_off += (uint32_t)(max_stack_depth * ff.stack_stride);
    ff.pipe_tmp_off = cur_off;
    if (needs_pipe_tmp) {
        cur_off += 256; /* scratch area for fused pipelines / structs / spawn & par calls */
    }
    ff.frame_bytes = (cur_off + 15u) & ~15u;

    /* Prologue */
    e_sub_imm(a, R_SP, R_SP, ff.frame_bytes);
    e_stp_x_off(a, R_FP, R_LR, R_SP, 0);
    e_stp_x_off(a, R_ENV, 24, R_SP, 16);
    if (save_gp_hi) {
        e_stp_x_off(a, 25, 26, R_SP, save_gp_hi_off);
        e_stp_x_off(a, 27, R_XZR, R_SP, save_gp_hi_off + 16);
    }
    if (save_fp_lo) e_stp_d_off(a, 8, 9, R_SP, save_fp_lo_off);
    if (save_fp_hi) e_stp_d_off(a, 10, 11, R_SP, save_fp_hi_off);

    e_mov(a, R_ENV, R_X0);

    /* Depth check & decrement (`x22 = depth_rem`) */
    uint32_t s0 = chunk->code_len ? chunk->spans[0] : 0;
    uint32_t e0 = chunk->code_len ? chunk->span_ends[0] : 0;
    e_subs_imm(a, R_DEPTH, R_DEPTH, 1);
    e_bcond_fix(a, CC_LT, FIX_LOCAL, 62);
    size_t br_depth_ok = a->len;
    e_b_fix(a, FIX_LOCAL, 61);
    ff.local_labels[62] = a->len;
    emit_trap_jump(&ff, JIT_ERR_STACK_OVERFLOW, s0, e0);
    (void)br_depth_ok;
    ff.local_labels[61] = a->len;

    emit_cancel_check(&ff, s0, e0, false);

    /* tail_entry_off: TailCallSelf jumps directly here! Re-allocates captured cells & binds incoming args */
    ff.tail_entry_off = a->len;
    for (uint16_t l = 0; l < chunk->local_count; l++) {
        if (sp->captured_locals[l]) {
            emit_alloc_cells(&ff, 1, R_X9);
            e_str_x(a, R_X9, R_SP, ff.cap_off[l]);
        }
    }

    /* Bind incoming register arguments -> local slots */
    int next_gp = 1, next_fp = 0;
    for (size_t i = 0; i < sp->arg_count; i++) {
        JitType at = sp->arg_types[i];
        size_t slots = rush_jit_type_slots(plan, at);
        if (at.kind == JIT_FLOAT) {
            emit_store_local_f64(&ff, (uint16_t)i, next_fp++);
        } else if (at.kind == JIT_VEC2 || at.kind == JIT_VEC3 || at.kind == JIT_VEC4) {
            for (size_t lane = 0; lane < slots; lane++) {
                e_str_d(a, next_fp++, R_SP, ff.local_off[i] + (uint32_t)(lane * 8u));
            }
        } else if (slots == 1) {
            emit_store_local_gp(&ff, (uint16_t)i, next_gp++);
        } else {
            free(ff.pc_offs);
            return false;
        }
    }

    /* Emit instructions per basic block */
    for (size_t pc = 0; pc < chunk->code_len; pc++) {
        ff.pc_offs[pc] = a->len;
        if (!sp->states[pc].reachable) continue;
        if (sp->resolved[pc].fused_skip) continue;

        /* At block start, charge fuel for straight-line run until next branch/block start */
        if (sp->block_starts[pc]) {
            if (pc > 0) emit_cancel_check(&ff, chunk->spans[pc], chunk->span_ends[pc], true);
            size_t end_pc = pc + 1;
            while (end_pc < chunk->code_len && !sp->block_starts[end_pc]) end_pc++;
            uint32_t cost = (uint32_t)(end_pc - pc);
            emit_fuel_charge(&ff, cost, chunk->spans[pc], chunk->span_ends[pc]);
        }

        const JitInsnState *st = &sp->states[pc];
        RushInstr ins = chunk->code[pc];
        uint32_t sp_s = chunk->spans[pc];
        uint32_t sp_e = chunk->span_ends[pc];
        size_t top = st->stack_len;

        switch ((RushOpcode)ins.op) {
            case OP_CONST: {
                RushVal cv = chunk->constants[ins.b];
                if (rush_is_float(cv)) {
                    e_fmov_dconst(a, 0, rush_as_float(cv));
                    emit_store_f64(&ff, top, 0);
                } else if (rush_is_int(cv)) {
                    e_mov_imm64(a, R_X9, (uint64_t)rush_as_int(cv));
                    emit_store_scalar_gp(&ff, top, R_X9);
                } else if (rush_is_bool(cv)) {
                    e_movz32(a, R_X9, rush_as_bool(cv) ? 1 : 0, 0);
                    emit_store_scalar_gp(&ff, top, R_X9);
                } else if (rush_is_null(cv) || rush_is_obj_kind(cv, OBJ_STR)) {
                    emit_store_scalar_gp(&ff, top, R_XZR);
                }
                break;
            }
            case OP_NULL:
            case OP_FALSE:
                emit_store_scalar_gp(&ff, top, R_XZR);
                break;
            case OP_TRUE:
                e_movz32(a, R_X9, 1, 0);
                emit_store_scalar_gp(&ff, top, R_X9);
                break;
            case OP_POP:
                break;
            case OP_DUP: {
                size_t slots = rush_jit_type_slots(plan, st->stack[top - 1]);
                for (size_t i = 0; i < slots; i++) {
                    e_ldr_x(a, R_X9, R_SP, stack_slot_off(&ff, top - 1, i));
                    e_str_x(a, R_X9, R_SP, stack_slot_off(&ff, top, i));
                }
                break;
            }
            case OP_GET_LOCAL:
                emit_load_to_stack_from_local(&ff, ins.a, top, st->locals[ins.a]);
                break;
            case OP_SET_LOCAL:
                emit_store_stack_to_local(&ff, top - 1, ins.a, st->stack[top - 1]);
                break;
            case OP_INIT_CELL:
                if (sp->captured_locals[ins.a]) {
                    emit_alloc_cells(&ff, 1, R_X9);
                    e_str_x(a, R_X9, R_SP, ff.cap_off[ins.a]);
                }
                break;
            case OP_GET_UPVAL: {
                JitType ut = sp->upval_types[ins.a];
                e_ldr_x(a, R_X9, R_ENV, (uint32_t)(ins.a * 8u)); /* cell_ptr */
                e_ldr_x(a, R_X10, R_X9, 0);
                if (ut.kind == JIT_FLOAT) {
                    emit_store_scalar_gp(&ff, top, R_X10);
                } else {
                    emit_store_scalar_gp(&ff, top, R_X10);
                }
                break;
            }
            case OP_SET_UPVAL: {
                e_ldr_x(a, R_X9, R_ENV, (uint32_t)(ins.a * 8u));
                emit_load_scalar_gp(&ff, top - 1, R_X10);
                e_str_x(a, R_X10, R_X9, 0);
                break;
            }
            case OP_ADD_LOCAL_IMM: {
                RushVal cv = chunk->constants[ins.b];
                if (st->locals[ins.a].kind == JIT_FLOAT) {
                    double rhs = rush_is_float(cv) ? rush_as_float(cv) : (double)rush_as_int(cv);
                    emit_load_local_f64(&ff, ins.a, 0);
                    e_fmov_dconst(a, 1, rhs);
                    e_fadd(a, 0, 0, 1);
                    emit_store_local_f64(&ff, ins.a, 0);
                    emit_store_f64(&ff, top, 0);
                } else {
                    int64_t rhs = rush_is_int(cv) ? rush_as_int(cv) : (int64_t)rush_as_float(cv);
                    emit_load_local_gp(&ff, ins.a, R_X9);
                    e_mov_imm64(a, R_X10, (uint64_t)rhs);
                    e_adds(a, R_X9, R_X9, R_X10);
                    size_t br_ok = a->len; emit32(a, 0x54000000u | (CC_VS ^ 1));
                    emit_trap_jump(&ff, JIT_ERR_INT_OVERFLOW, sp_s, sp_e);
                    size_t here = a->len;
                    a->code[br_ok] = 0x54000000u | (((uint32_t)(here - br_ok) & 0x7FFFFu) << 5) | (CC_VS ^ 1);
                    emit_store_local_gp(&ff, ins.a, R_X9);
                    emit_store_scalar_gp(&ff, top, R_X9);
                }
                break;
            }
            case OP_COERCE_INT_LOCAL: {
                if (st->locals[ins.a].kind == JIT_FLOAT) {
                    emit_load_local_f64(&ff, ins.a, 0);
                    e_mov(a, R_X0, R_CTX);
                    e_mov_imm64(a, R_X1, sp_s);
                    e_mov_imm64(a, R_X2, sp_e);
                    e_call_ptr(a, (const void *)rush_jit_coerce_f64_to_i64);
                    emit_check_ctx_err(&ff);
                    emit_store_local_gp(&ff, ins.a, R_X0);
                }
                break;
            }
            case OP_COERCE_INT: {
                if (st->stack[top - 1].kind == JIT_FLOAT) {
                    emit_load_f64(&ff, top - 1, 0);
                    e_mov(a, R_X0, R_CTX);
                    e_mov_imm64(a, R_X1, sp_s);
                    e_mov_imm64(a, R_X2, sp_e);
                    e_call_ptr(a, (const void *)rush_jit_coerce_f64_to_i64);
                    emit_check_ctx_err(&ff);
                    emit_store_scalar_gp(&ff, top - 1, R_X0);
                }
                break;
            }
            case OP_MAKE_CLOSURE: {
                const RushChunk *fn = plan->bc->chunks[ins.b];
                if (fn->upval_len == 0) {
                    emit_store_scalar_gp(&ff, top, R_XZR);
                } else {
                    emit_alloc_cells(&ff, (uint32_t)fn->upval_len, R_X12);
                    for (size_t ui = 0; ui < fn->upval_len; ui++) {
                        RushUpvalDesc d = fn->upvalues[ui];
                        if (d.is_local) {
                            e_ldr_x(a, R_X9, R_SP, ff.cap_off[d.index]);
                        } else {
                            e_ldr_x(a, R_X9, R_ENV, (uint32_t)(d.index * 8u));
                        }
                        e_str_x(a, R_X9, R_X12, (uint32_t)(ui * 8u));
                    }
                    emit_store_scalar_gp(&ff, top, R_X12);
                }
                break;
            }
            case OP_ADD:
            case OP_SUB:
            case OP_MUL:
            case OP_DIV:
            case OP_MOD:
            case OP_POW: {
                JitType l = st->stack[top - 2], r = st->stack[top - 1];
                /* FMA fusion check: `a * b + c` or `a * b - c`! */
                if (ins.op == OP_MUL &&
                    (sp->resolved[pc].fuse_fmadd_next || sp->resolved[pc].fuse_fmsub_next)) {
                    emit_load_f64(&ff, top - 2, 1); /* d1 = a */
                    emit_load_f64(&ff, top - 1, 2); /* d2 = b */
                    /* Check stack at pc + 1: after MUL pops 2 and pushes 1, ADD pops [top-3] and MUL result */
                    emit_load_f64(&ff, top - 3, 3); /* d3 = c? WAIT: check stack order! */
                    /* Case 1: c + (a * b) -> [c, a, b] -> MUL -> [c, a*b] -> ADD/SUB! Look at `acc + dot * weight`:
                       sp[top-3] is `c`, sp[top-2] is `a`, sp[top-1] is `b`.
                       If ADD: `c + a * b` == `fmadd d0, d1, d2, d3`!
                       If SUB: `c - a * b` == `fmsub d0, d1, d2, d3`!
                       Case 2: What if `(a * b) + c`? Then BEFORE `OP_MUL`, `c` wasn't evaluated yet; `c` is pushed AFTER `OP_MUL`, so `OP_ADD` isn't at `pc + 1`! So whenever `OP_MUL` is immediately followed by `OP_ADD` at `pc+1`, the 3 values `[c, a, b]` MUST all already be on stack (`[top-3]=c, [top-2]=a, [top-1]=b`)!
                       Result goes to `top - 3`! */
                    if (sp->resolved[pc].fuse_fmadd_next) {
                        e_fmadd(a, 0, 1, 2, 3); /* d3 + d1 * d2 */
                    } else {
                        emit32(a, 0x1F408000u | (2u << 16) | (3u << 10) | (1u << 5) | 0u); /* FMSUB d0, d1, d2, d3 = d3 - d1*d2 */
                    }
                    emit_store_f64(&ff, top - 3, 0);
                    break;
                }

                /* NEON 128-bit Vector ops */
                if ((l.kind == JIT_VEC2 || l.kind == JIT_VEC3 || l.kind == JIT_VEC4) && r.kind == l.kind) {
                    e_ldr_q(a, 0, R_SP, stack_slot_off(&ff, top - 2, 0));
                    e_ldr_q(a, 2, R_SP, stack_slot_off(&ff, top - 1, 0));
                    if (ins.op == OP_ADD) e_fadd_2d(a, 0, 0, 2);
                    else if (ins.op == OP_SUB) e_fsub_2d(a, 0, 0, 2);
                    else if (ins.op == OP_MUL) e_fmul_2d(a, 0, 0, 2);
                    else if (ins.op == OP_DIV) e_fdiv_2d(a, 0, 0, 2);
                    e_str_q(a, 0, R_SP, stack_slot_off(&ff, top - 2, 0));
                    if (l.kind == JIT_VEC3 || l.kind == JIT_VEC4) {
                        e_ldr_q(a, 1, R_SP, stack_slot_off(&ff, top - 2, 2));
                        e_ldr_q(a, 3, R_SP, stack_slot_off(&ff, top - 1, 2));
                        if (ins.op == OP_ADD) e_fadd_2d(a, 1, 1, 3);
                        else if (ins.op == OP_SUB) e_fsub_2d(a, 1, 1, 3);
                        else if (ins.op == OP_MUL) e_fmul_2d(a, 1, 1, 3);
                        else if (ins.op == OP_DIV) e_fdiv_2d(a, 1, 1, 3);
                        e_str_q(a, 1, R_SP, stack_slot_off(&ff, top - 2, 2));
                    }
                    break;
                }
                /* Vector * scalar or scalar * Vector via NEON dup.2d + fmul.2d */
                if ((l.kind >= JIT_VEC2 && l.kind <= JIT_VEC4) && (r.kind == JIT_FLOAT || r.kind == JIT_INT)) {
                    if (r.kind == JIT_INT) { emit_load_scalar_gp(&ff, top - 1, R_X9); e_scvtf(a, 4, R_X9); }
                    else { emit_load_f64(&ff, top - 1, 4); }
                    e_dup_2d0(a, 4, 4);
                    e_ldr_q(a, 0, R_SP, stack_slot_off(&ff, top - 2, 0));
                    if (ins.op == OP_MUL) e_fmul_2d(a, 0, 0, 4); else e_fdiv_2d(a, 0, 0, 4);
                    e_str_q(a, 0, R_SP, stack_slot_off(&ff, top - 2, 0));
                    if (l.kind != JIT_VEC2) {
                        e_ldr_q(a, 1, R_SP, stack_slot_off(&ff, top - 2, 2));
                        if (ins.op == OP_MUL) e_fmul_2d(a, 1, 1, 4); else e_fdiv_2d(a, 1, 1, 4);
                        e_str_q(a, 1, R_SP, stack_slot_off(&ff, top - 2, 2));
                    }
                    break;
                }
                if ((r.kind >= JIT_VEC2 && r.kind <= JIT_VEC4) && (l.kind == JIT_FLOAT || l.kind == JIT_INT)) {
                    if (l.kind == JIT_INT) { emit_load_scalar_gp(&ff, top - 2, R_X9); e_scvtf(a, 4, R_X9); }
                    else { emit_load_f64(&ff, top - 2, 4); }
                    e_dup_2d0(a, 4, 4);
                    e_ldr_q(a, 0, R_SP, stack_slot_off(&ff, top - 1, 0));
                    e_fmul_2d(a, 0, 0, 4);
                    e_str_q(a, 0, R_SP, stack_slot_off(&ff, top - 2, 0));
                    if (r.kind != JIT_VEC2) {
                        e_ldr_q(a, 1, R_SP, stack_slot_off(&ff, top - 1, 2));
                        e_fmul_2d(a, 1, 1, 4);
                        e_str_q(a, 1, R_SP, stack_slot_off(&ff, top - 2, 2));
                    }
                    break;
                }

                /* Integer ops (including mixed Int + exact_int Float) */
                JitType res_ty = st->stack_len >= 2 ? (ins.op == OP_POW ? (JitType){.kind = JIT_FLOAT} : st->stack[top - 2]) : l;
                bool do_int = (l.kind == JIT_INT && r.kind == JIT_INT) ||
                              (l.kind == JIT_INT && r.kind == JIT_FLOAT && st->stack_exact_int[top - 1] && ins.op != OP_POW) ||
                              (r.kind == JIT_INT && l.kind == JIT_FLOAT && st->stack_exact_int[top - 2] && ins.op != OP_POW);
                (void)res_ty;
                if (do_int) {
                    if (l.kind == JIT_INT) emit_load_scalar_gp(&ff, top - 2, R_X9);
                    else { emit_load_f64(&ff, top - 2, 0); e_fcvtzs(a, R_X9, 0); }
                    if (r.kind == JIT_INT) emit_load_scalar_gp(&ff, top - 1, R_X10);
                    else { emit_load_f64(&ff, top - 1, 0); e_fcvtzs(a, R_X10, 0); }

                    if (ins.op == OP_ADD) {
                        e_adds(a, R_X11, R_X9, R_X10);
                        size_t br = a->len; emit32(a, 0x54000000u | (CC_VS ^ 1));
                        emit_trap_jump(&ff, JIT_ERR_INT_OVERFLOW, sp_s, sp_e);
                        size_t h = a->len; a->code[br] = 0x54000000u | (((uint32_t)(h - br) & 0x7FFFFu) << 5) | (CC_VS ^ 1);
                    } else if (ins.op == OP_SUB) {
                        e_subs(a, R_X11, R_X9, R_X10);
                        size_t br = a->len; emit32(a, 0x54000000u | (CC_VS ^ 1));
                        emit_trap_jump(&ff, JIT_ERR_INT_OVERFLOW, sp_s, sp_e);
                        size_t h = a->len; a->code[br] = 0x54000000u | (((uint32_t)(h - br) & 0x7FFFFu) << 5) | (CC_VS ^ 1);
                    } else if (ins.op == OP_MUL) {
                        e_mul(a, R_X11, R_X9, R_X10);
                        e_smulh(a, R_X12, R_X9, R_X10);
                        e_cmp_asr63(a, R_X12, R_X11);
                        size_t br = a->len; emit32(a, 0x54000000u | CC_EQ);
                        emit_trap_jump(&ff, JIT_ERR_INT_OVERFLOW, sp_s, sp_e);
                        size_t h = a->len; a->code[br] = 0x54000000u | (((uint32_t)(h - br) & 0x7FFFFu) << 5) | CC_EQ;
                    } else if (ins.op == OP_DIV || ins.op == OP_MOD) {
                        size_t br_nz = a->len; emit32(a, 0xB5000000u | R_X10);
                        emit_trap_jump(&ff, JIT_ERR_DIV_ZERO, sp_s, sp_e);
                        size_t h = a->len; a->code[br_nz] = 0xB5000000u | (((uint32_t)(h - br_nz) & 0x7FFFFu) << 5) | R_X10;
                        e_sdiv(a, R_X11, R_X9, R_X10);
                        if (ins.op == OP_MOD) e_msub(a, R_X11, R_X11, R_X10, R_X9);
                    }
                    emit_store_scalar_gp(&ff, top - 2, R_X11);
                    break;
                }

                /* Float arithmetic */
                if (ins.op == OP_MOD) {
                    if (l.kind == JIT_INT) { emit_load_scalar_gp(&ff, top - 2, R_X9); e_scvtf(a, 0, R_X9); emit_store_f64(&ff, top - 2, 0); }
                    if (r.kind == JIT_INT) { emit_load_scalar_gp(&ff, top - 1, R_X9); e_scvtf(a, 1, R_X9); emit_store_f64(&ff, top - 1, 1); }
                    emit_inline_f64_mod(&ff, top - 2, top - 1, top - 2, sp_s, sp_e);
                    break;
                }

                if (l.kind == JIT_INT) { emit_load_scalar_gp(&ff, top - 2, R_X9); e_scvtf(a, 0, R_X9); }
                else { emit_load_f64(&ff, top - 2, 0); }
                if (r.kind == JIT_INT) { emit_load_scalar_gp(&ff, top - 1, R_X9); e_scvtf(a, 1, R_X9); }
                else { emit_load_f64(&ff, top - 1, 1); }

                if (ins.op == OP_ADD) e_fadd(a, 0, 0, 1);
                else if (ins.op == OP_SUB) e_fsub(a, 0, 0, 1);
                else if (ins.op == OP_MUL) e_fmul(a, 0, 0, 1);
                else if (ins.op == OP_DIV) {
                    e_fcmp_zero(a, 1);
                    size_t br = a->len; emit32(a, 0x54000000u | CC_NE);
                    emit_trap_jump(&ff, JIT_ERR_DIV_ZERO, sp_s, sp_e);
                    size_t h = a->len; a->code[br] = 0x54000000u | (((uint32_t)(h - br) & 0x7FFFFu) << 5) | CC_NE;
                    e_fdiv(a, 0, 0, 1);
                } else if (ins.op == OP_POW) {
                    double (*pfn)(double, double) = pow;
                    e_call_ptr(a, (const void *)pfn);
                }
                emit_store_f64(&ff, top - 2, 0);
                break;
            }
            case OP_BIT_AND:
            case OP_BIT_OR:
            case OP_BIT_XOR:
            case OP_SHL:
            case OP_SHR: {
                JitType l = st->stack[top - 2], r = st->stack[top - 1];
                if (l.kind == JIT_INT) emit_load_scalar_gp(&ff, top - 2, R_X9);
                else { emit_load_f64(&ff, top - 2, 0); e_mov(a, R_X0, R_CTX); e_mov_imm64(a, R_X1, sp_s); e_mov_imm64(a, R_X2, sp_e); e_call_ptr(a, (const void *)rush_jit_coerce_f64_to_i64); emit_check_ctx_err(&ff); e_mov(a, R_X9, R_X0); }
                if (r.kind == JIT_INT) emit_load_scalar_gp(&ff, top - 1, R_X10);
                else { emit_load_f64(&ff, top - 1, 0); e_mov(a, R_X0, R_CTX); e_mov_imm64(a, R_X1, sp_s); e_mov_imm64(a, R_X2, sp_e); e_call_ptr(a, (const void *)rush_jit_coerce_f64_to_i64); emit_check_ctx_err(&ff); e_mov(a, R_X10, R_X0); }
                if (ins.op == OP_BIT_AND) e_and(a, R_X9, R_X9, R_X10);
                else if (ins.op == OP_BIT_OR) e_orr(a, R_X9, R_X9, R_X10);
                else if (ins.op == OP_BIT_XOR) e_eor(a, R_X9, R_X9, R_X10);
                else if (ins.op == OP_SHL) e_lslv(a, R_X9, R_X9, R_X10);
                else e_asrv(a, R_X9, R_X9, R_X10);
                emit_store_scalar_gp(&ff, top - 2, R_X9);
                break;
            }
            case OP_NEG: {
                JitType t = st->stack[top - 1];
                if (t.kind == JIT_INT) {
                    emit_load_scalar_gp(&ff, top - 1, R_X9);
                    e_subs(a, R_X9, R_XZR, R_X9);
                    emit_store_scalar_gp(&ff, top - 1, R_X9);
                } else if (t.kind == JIT_FLOAT) {
                    emit_load_f64(&ff, top - 1, 0);
                    e_fneg(a, 0, 0);
                    emit_store_f64(&ff, top - 1, 0);
                } else {
                    e_ldr_q(a, 0, R_SP, stack_slot_off(&ff, top - 1, 0));
                    e_fneg_2d(a, 0, 0);
                    e_str_q(a, 0, R_SP, stack_slot_off(&ff, top - 1, 0));
                    if (t.kind != JIT_VEC2) {
                        e_ldr_q(a, 1, R_SP, stack_slot_off(&ff, top - 1, 2));
                        e_fneg_2d(a, 1, 1);
                        e_str_q(a, 1, R_SP, stack_slot_off(&ff, top - 1, 2));
                    }
                }
                break;
            }
            case OP_POS:
                break;
            case OP_NOT: {
                emit_load_scalar_gp(&ff, top - 1, R_X9);
                e_movz32(a, R_X10, 1, 0);
                e_eor(a, R_X9, R_X9, R_X10);
                emit_store_scalar_gp(&ff, top - 1, R_X9);
                break;
            }
            case OP_BIT_NOT: {
                if (st->stack[top - 1].kind == JIT_INT) {
                    emit_load_scalar_gp(&ff, top - 1, R_X9);
                } else {
                    emit_load_f64(&ff, top - 1, 0);
                    e_mov(a, R_X0, R_CTX);
                    e_mov_imm64(a, R_X1, sp_s);
                    e_mov_imm64(a, R_X2, sp_e);
                    e_call_ptr(a, (const void *)rush_jit_coerce_f64_to_i64);
                    emit_check_ctx_err(&ff);
                    e_mov(a, R_X9, R_X0);
                }
                e_mvn(a, R_X9, R_X9);
                emit_store_scalar_gp(&ff, top - 1, R_X9);
                break;
            }
            case OP_EQ:
            case OP_NEQ:
            case OP_LT:
            case OP_LE:
            case OP_GT:
            case OP_GE: {
                JitType l = st->stack[top - 2], r = st->stack[top - 1];
                if (l.kind == JIT_INT && r.kind == JIT_INT) {
                    emit_load_scalar_gp(&ff, top - 2, R_X9);
                    emit_load_scalar_gp(&ff, top - 1, R_X10);
                    e_cmp(a, R_X9, R_X10);
                    int cc = ins.op == OP_EQ ? CC_EQ : ins.op == OP_NEQ ? CC_NE
                           : ins.op == OP_LT ? CC_LT : ins.op == OP_LE  ? CC_LE
                           : ins.op == OP_GT ? CC_GT : CC_GE;
                    e_cset(a, R_X9, cc);
                    emit_store_scalar_gp(&ff, top - 2, R_X9);
                } else if ((l.kind == JIT_BOOL || l.kind == JIT_NULL) && l.kind == r.kind) {
                    emit_load_scalar_gp(&ff, top - 2, R_X9);
                    emit_load_scalar_gp(&ff, top - 1, R_X10);
                    e_cmp(a, R_X9, R_X10);
                    e_cset(a, R_X9, ins.op == OP_EQ ? CC_EQ : CC_NE);
                    emit_store_scalar_gp(&ff, top - 2, R_X9);
                } else if (l.kind == JIT_FLOAT && r.kind == JIT_FLOAT) {
                    emit_load_f64(&ff, top - 2, 0);
                    emit_load_f64(&ff, top - 1, 1);
                    e_fcmp(a, 0, 1);
                    int cc = ins.op == OP_EQ ? CC_EQ : ins.op == OP_NEQ ? CC_NE
                           : ins.op == OP_LT ? CC_MI : ins.op == OP_LE  ? CC_LS
                           : ins.op == OP_GT ? CC_GT : CC_GE;
                    e_cset(a, R_X9, cc);
                    emit_store_scalar_gp(&ff, top - 2, R_X9);
                } else {
                    /* Mixed Int and Float comparison via exact helper */
                    bool l_int = (l.kind == JIT_INT);
                    if (l_int) {
                        emit_load_scalar_gp(&ff, top - 2, R_X0);
                        emit_load_f64(&ff, top - 1, 0);
                    } else {
                        emit_load_scalar_gp(&ff, top - 1, R_X0);
                        emit_load_f64(&ff, top - 2, 0);
                    }
                    if (ins.op == OP_EQ || ins.op == OP_NEQ) {
                        e_call_ptr(a, (const void *)rush_jit_int_f64_eq_helper);
                        if (ins.op == OP_NEQ) { e_movz32(a, R_X9, 1, 0); e_eor(a, R_X0, R_X0, R_X9); }
                        emit_store_scalar_gp(&ff, top - 2, R_X0);
                    } else {
                        e_call_ptr(a, (const void *)rush_jit_int_f64_cmp_helper);
                        /* cmp == 2 means NaN (all ordered cmps false) */
                        e_movz32(a, R_X9, 2, 0);
                        e_cmp(a, R_X0, R_X9);
                        size_t br_nan = a->len; emit32(a, 0x54000000u | CC_NE);
                        emit_store_scalar_gp(&ff, top - 2, R_XZR);
                        size_t br_end = a->len; emit32(a, 0x14000000u);
                        size_t h_ord = a->len;
                        a->code[br_nan] = 0x54000000u | (((uint32_t)(h_ord - br_nan) & 0x7FFFFu) << 5) | CC_NE;
                        emit32(a, 0x7100001Fu | (R_X0 << 5)); /* cmp w0, #0 */
                        int cc;
                        if (l_int) {
                            cc = ins.op == OP_LT ? CC_LT : ins.op == OP_LE ? CC_LE : ins.op == OP_GT ? CC_GT : CC_GE;
                        } else {
                            cc = ins.op == OP_LT ? CC_GT : ins.op == OP_LE ? CC_GE : ins.op == OP_GT ? CC_LT : CC_LE;
                        }
                        e_cset(a, R_X9, cc);
                        emit_store_scalar_gp(&ff, top - 2, R_X9);
                        size_t h_end = a->len;
                        a->code[br_end] = 0x14000000u | ((uint32_t)(h_end - br_end) & 0x3FFFFFFu);
                    }
                }
                break;
            }
            case OP_JMP:
                e_b_fix(a, FIX_PC, ins.b);
                break;
            case OP_JMP_IF_FALSE:
                emit_load_scalar_gp(&ff, top - 1, R_X9);
                e_cbz_fix(a, R_X9, FIX_PC, ins.b);
                break;
            case OP_JMP_IF_TRUE:
                emit_load_scalar_gp(&ff, top - 1, R_X9);
                e_cbnz_fix(a, R_X9, FIX_PC, ins.b);
                break;
            case OP_JMP_IF_FALSE_PEEK:
                emit_load_scalar_gp(&ff, top - 1, R_X9);
                e_cbz_fix(a, R_X9, FIX_PC, ins.b);
                break;
            case OP_JMP_IF_TRUE_PEEK:
                emit_load_scalar_gp(&ff, top - 1, R_X9);
                e_cbnz_fix(a, R_X9, FIX_PC, ins.b);
                break;
            case OP_REQUIRE_BOOL:
                break;
            case OP_FOR_PREP: {
                emit_load_f64(&ff, top - 1, 0);
                e_ldr_d(a, 1, R_SP, stack_slot_off(&ff, top - 1, 1));
                e_ldr_d(a, 2, R_SP, stack_slot_off(&ff, top - 1, 2));
                e_mov(a, R_X0, R_CTX);
                e_mov_imm64(a, R_X1, sp_s);
                e_mov_imm64(a, R_X2, sp_e);
                e_call_ptr(a, (const void *)rush_jit_range_check);
                emit_check_ctx_err(&ff);
                for (size_t lane = 0; lane < 3; lane++) {
                    e_ldr_x(a, R_X9, R_SP, stack_slot_off(&ff, top - 1, lane));
                    e_str_x(a, R_X9, R_SP, ff.local_off[ins.a] + (uint32_t)(lane * 8u));
                }
                break;
            }
            case OP_FOR_STEP: {
                e_ldr_d(a, 0, R_SP, ff.local_off[ins.a] + 0u);  /* cur */
                e_ldr_d(a, 1, R_SP, ff.local_off[ins.a] + 8u);  /* end */
                e_ldr_d(a, 2, R_SP, ff.local_off[ins.a] + 16u); /* step */
                e_fcmp_zero(a, 2);
                size_t br_neg = a->len; emit32(a, 0x54000000u | CC_LT);
                /* forward: cur < end -> CC_MI */
                e_fcmp(a, 0, 1);
                size_t br_fwd_ok = a->len; emit32(a, 0x54000000u | CC_MI);
                e_b_fix(a, FIX_PC, ins.b);
                /* backward: cur > end -> CC_GT */
                size_t l_neg = a->len;
                a->code[br_neg] = 0x54000000u | (((uint32_t)(l_neg - br_neg) & 0x7FFFFu) << 5) | CC_LT;
                e_fcmp(a, 0, 1);
                size_t br_rev_ok = a->len; emit32(a, 0x54000000u | CC_GT);
                e_b_fix(a, FIX_PC, ins.b);

                size_t l_cont = a->len;
                a->code[br_fwd_ok] = 0x54000000u | (((uint32_t)(l_cont - br_fwd_ok) & 0x7FFFFu) << 5) | CC_MI;
                a->code[br_rev_ok] = 0x54000000u | (((uint32_t)(l_cont - br_rev_ok) & 0x7FFFFu) << 5) | CC_GT;
                emit_store_f64(&ff, top, 0);
                e_fadd(a, 3, 0, 2);
                e_str_d(a, 3, R_SP, ff.local_off[ins.a] + 0u);
                break;
            }
            case OP_BUILD_STRUCT: {
                const JitStructLayout *sl = &plan->structs[ins.a];
                size_t base = top - sl->desc->field_count;
                /* Flatten all field slots contiguously into stack[base] */
                for (size_t fi = 0; fi < sl->desc->field_count; fi++) {
                    size_t fslots = rush_jit_type_slots(plan, sl->field_types[fi]);
                    for (size_t k = 0; k < fslots; k++) {
                        e_ldr_x(a, R_X9, R_SP, stack_slot_off(&ff, base + fi, k));
                        e_str_x(a, R_X9, R_SP, ff.pipe_tmp_off + (uint32_t)((sl->field_offsets[fi] + k) * 8u));
                    }
                }
                for (size_t s_i = 0; s_i < sl->total_slots; s_i++) {
                    e_ldr_x(a, R_X9, R_SP, ff.pipe_tmp_off + (uint32_t)(s_i * 8u));
                    e_str_x(a, R_X9, R_SP, stack_slot_off(&ff, base, s_i));
                }
                break;
            }
            case OP_GET_FIELD: {
                JitType obj_ty = st->stack[top - 1];
                const char *fname = ((RushObjStr *)rush_as_obj(chunk->constants[ins.b]))->data;
                if (obj_ty.kind == JIT_STRUCT) {
                    const JitResolvedOp *ro = &sp->resolved[pc];
                    for (uint16_t k = 0; k < ro->field_slot_count; k++) {
                        e_ldr_x(a, R_X9, R_SP, stack_slot_off(&ff, top - 1, ro->field_slot_offset + k));
                        e_str_x(a, R_X9, R_SP, ff.pipe_tmp_off + (uint32_t)(k * 8u));
                    }
                    for (uint16_t k = 0; k < ro->field_slot_count; k++) {
                        e_ldr_x(a, R_X9, R_SP, ff.pipe_tmp_off + (uint32_t)(k * 8u));
                        e_str_x(a, R_X9, R_SP, stack_slot_off(&ff, top - 1, k));
                    }
                } else {
                    /* Vector swizzle */
                    size_t slen = strlen(fname);
                    for (size_t k = 0; k < slen; k++) {
                        char ch = fname[k];
                        size_t lane = (ch == 'x' || ch == 'r') ? 0 : (ch == 'y' || ch == 'g') ? 1 : (ch == 'z' || ch == 'b') ? 2 : 3;
                        e_ldr_x(a, R_X9, R_SP, stack_slot_off(&ff, top - 1, lane));
                        e_str_x(a, R_X9, R_SP, ff.pipe_tmp_off + (uint32_t)(k * 8u));
                    }
                    for (size_t k = 0; k < slen; k++) {
                        e_ldr_x(a, R_X9, R_SP, ff.pipe_tmp_off + (uint32_t)(k * 8u));
                        e_str_x(a, R_X9, R_SP, stack_slot_off(&ff, top - 1, k));
                    }
                }
                break;
            }
            case OP_CALL_SELF:
            case OP_TAIL_CALL_SELF: {
                size_t c_argc = ins.a;
                size_t base = top - c_argc;
                const JitResolvedOp *ro = &sp->resolved[pc];
                if (ro->kind == JIT_RES_SPAWN) {
                    uint32_t target_id = (uint32_t)ro->target_spec_id;
                    const JitFuncSpec *tspec = plan->specs[target_id];
                    a->need_spawn_thunk[target_id] = true;
                    size_t slot_off = 0;
                    for (size_t i = 0; i < c_argc; i++) {
                        size_t nsl = rush_jit_type_slots(plan, tspec->arg_types[i]);
                        for (size_t lane = 0; lane < nsl; lane++) {
                            e_ldr_x(a, R_X9, R_SP, stack_slot_off(&ff, base + i, lane));
                            e_str_x(a, R_X9, R_SP, ff.pipe_tmp_off + (uint32_t)(slot_off * 8u));
                            slot_off++;
                        }
                    }
                    e_mov(a, R_X0, R_CTX);
                    e_movz32(a, R_X1, (uint16_t)target_id, 0);
                    e_mov(a, R_X2, R_ENV);
                    e_add_imm(a, R_X3, R_SP, ff.pipe_tmp_off);
                    e_mov_imm64(a, R_X4, slot_off);
                    e_movz32(a, R_X5, (uint16_t)tspec->return_type.kind, 0);
                    e_call_ptr(a, (const void *)rush_jit_spawn);
                    emit_check_ctx_err(&ff);
                    emit_store_scalar_gp(&ff, base, R_X0);
                    break;
                }
                if (ins.op == OP_TAIL_CALL_SELF && ro->kind == JIT_RES_SELF &&
                    pc + 1 < chunk->code_len && chunk->code[pc + 1].op == OP_RETURN) {
                    emit_cancel_check(&ff, sp_s, sp_e, true);
                    if (!emit_pack_call_args(&ff, base, c_argc, &st->stack[base], sp, R_ENV)) {
                        free(ff.pc_offs);
                        return false;
                    }
                    e_b_fix(a, FIX_TAIL_ENTRY, 0);
                    break;
                }
                uint32_t target_id = (ro->kind == JIT_RES_SELF) ? sp->spec_id : (uint32_t)ro->target_spec_id;
                const JitFuncSpec *tspec = plan->specs[target_id];
                if (!emit_pack_call_args(&ff, base, c_argc, &st->stack[base], tspec, R_ENV)) {
                    free(ff.pc_offs);
                    return false;
                }
                if (ins.op == OP_TAIL_CALL_SELF) e_add_imm(a, R_DEPTH, R_DEPTH, 1);
                e_bl_spec(a, target_id);
                emit_check_ctx_err(&ff);
                if (ins.op == OP_TAIL_CALL_SELF) e_sub_imm(a, R_DEPTH, R_DEPTH, 1);
                emit_unpack_ret(&ff, base, tspec->return_type);
                break;
            }
            case OP_CALL:
            case OP_TAIL_CALL: {
                size_t c_argc = ins.a;
                size_t callee_idx = top - c_argc - 1;
                const JitResolvedOp *ro = &sp->resolved[pc];
                uint32_t target_id = (uint32_t)ro->target_spec_id;
                const JitFuncSpec *tspec = plan->specs[target_id];
                if (ro->kind == JIT_RES_SPAWN) {
                    a->need_spawn_thunk[target_id] = true;
                    emit_load_scalar_gp(&ff, callee_idx, R_X10);
                    size_t slot_off = 0;
                    for (size_t i = 0; i < c_argc; i++) {
                        size_t nsl = rush_jit_type_slots(plan, tspec->arg_types[i]);
                        for (size_t lane = 0; lane < nsl; lane++) {
                            e_ldr_x(a, R_X9, R_SP, stack_slot_off(&ff, callee_idx + 1u + i, lane));
                            e_str_x(a, R_X9, R_SP, ff.pipe_tmp_off + (uint32_t)(slot_off * 8u));
                            slot_off++;
                        }
                    }
                    e_mov(a, R_X0, R_CTX);
                    e_movz32(a, R_X1, (uint16_t)target_id, 0);
                    e_mov(a, R_X2, R_X10);
                    e_add_imm(a, R_X3, R_SP, ff.pipe_tmp_off);
                    e_mov_imm64(a, R_X4, slot_off);
                    e_movz32(a, R_X5, (uint16_t)tspec->return_type.kind, 0);
                    e_call_ptr(a, (const void *)rush_jit_spawn);
                    emit_check_ctx_err(&ff);
                    emit_store_scalar_gp(&ff, callee_idx, R_X0);
                    break;
                }
                emit_load_scalar_gp(&ff, callee_idx, R_X12); /* closure env */
                if (!emit_pack_call_args(&ff, callee_idx + 1, c_argc, &st->stack[callee_idx + 1], tspec, R_X12)) {
                    free(ff.pc_offs);
                    return false;
                }
                if (ins.op == OP_TAIL_CALL) e_add_imm(a, R_DEPTH, R_DEPTH, 1);
                e_bl_spec(a, target_id);
                emit_check_ctx_err(&ff);
                if (ins.op == OP_TAIL_CALL) e_sub_imm(a, R_DEPTH, R_DEPTH, 1);
                emit_unpack_ret(&ff, callee_idx, tspec->return_type);
                break;
            }
            case OP_CALL_BUILTIN: {
                size_t c_argc = ins.a;
                size_t base = top - c_argc;
                const JitResolvedOp *ro = &sp->resolved[pc];

                if (ro->kind == JIT_RES_ARENA_RUN) {
                    if (ro->arena_cost > ro->arena_cap) {
                        emit_trap_jump(&ff, JIT_ERR_REGION_BUDGET, sp_s, sp_e);
                        break;
                    }
                    uint32_t target_id = (uint32_t)ro->target_spec_id;
                    const JitFuncSpec *tspec = plan->specs[target_id];
                    emit_load_scalar_gp(&ff, base + 1, R_X0); /* closure env */
                    e_bl_spec(a, target_id);
                    emit_check_ctx_err(&ff);
                    emit_unpack_ret(&ff, base, tspec->return_type);
                    break;
                }

                if (ro->kind == JIT_RES_PAR_SUM || ro->kind == JIT_RES_PAR_COUNT ||
                    ro->kind == JIT_RES_PAR_FOLD) {
                    uint8_t op_k = (ro->kind == JIT_RES_PAR_SUM) ? 0u
                                 : (ro->kind == JIT_RES_PAR_COUNT) ? 1u : 2u;
                    JitType seq = ro->pipeline_seq;
                    uint32_t kid = register_par_kernel(a, op_k, seq, ro->fold_spec_id, sp_s, sp_e);
                    uint32_t cid = (op_k == 2u)
                        ? register_par_kernel(a, 3u, seq, ro->fold_spec_id, sp_s, sp_e)
                        : UINT32_MAX;

                    e_add_imm(a, R_X15, R_SP, ff.pipe_tmp_off);
                    e_movz32(a, R_X9, (uint16_t)kid, 0);
                    e_str_w(a, R_X9, R_X15, (uint32_t)offsetof(RushJitParCall, kernel_id));
                    e_mov_imm64(a, R_X9, (uint64_t)cid);
                    e_str_w(a, R_X9, R_X15, (uint32_t)offsetof(RushJitParCall, combine_id));
                    e_movz32(a, R_X9, (uint16_t)op_k, 0);
                    e_str_w(a, R_X9, R_X15, (uint32_t)offsetof(RushJitParCall, kind));
                    e_mov_imm64(a, R_X9, sp_s);
                    e_str_w(a, R_X9, R_X15, (uint32_t)offsetof(RushJitParCall, sp_s));
                    e_mov_imm64(a, R_X9, sp_e);
                    e_str_w(a, R_X9, R_X15, (uint32_t)offsetof(RushJitParCall, sp_e));
                    JitType acc_ty = (op_k == 2u)
                        ? plan->specs[ro->fold_spec_id]->arg_types[0]
                        : (op_k == 1u ? (JitType){.kind = JIT_INT} : (JitType){.kind = seq.elem_kind});
                    e_movz32(a, R_X9, acc_ty.kind == JIT_FLOAT ? 1u : 0u, 0);
                    e_str_w(a, R_X9, R_X15, (uint32_t)offsetof(RushJitParCall, acc_is_float));

                    /* Range bounds start, end, step */
                    e_ldr_x(a, R_X9, R_SP, stack_slot_off(&ff, base, 0));
                    e_str_x(a, R_X9, R_X15, (uint32_t)offsetof(RushJitParCall, start));
                    e_ldr_x(a, R_X9, R_SP, stack_slot_off(&ff, base, 1));
                    e_str_x(a, R_X9, R_X15, (uint32_t)offsetof(RushJitParCall, end));
                    e_ldr_x(a, R_X9, R_SP, stack_slot_off(&ff, base, 2));
                    e_str_x(a, R_X9, R_X15, (uint32_t)offsetof(RushJitParCall, step));

                    /* Stage closures at R_X15 + 128 */
                    for (uint8_t si = 0; si < seq.stage_count; si++) {
                        e_ldr_x(a, R_X9, R_SP, stack_slot_off(&ff, base, 3u + si));
                        e_str_x(a, R_X9, R_X15, 128u + (uint32_t)(si * 8u));
                    }
                    if (op_k == 2u) {
                        if (ro->acc_type.kind == JIT_INT && acc_ty.kind == JIT_FLOAT) {
                            emit_load_scalar_gp(&ff, base + 1u, R_X9);
                            e_scvtf(a, 0, R_X9);
                            e_str_d(a, 0, R_X15, (uint32_t)offsetof(RushJitParCall, init_acc));
                        } else {
                            e_ldr_x(a, R_X9, R_SP, stack_slot_off(&ff, base + 1u, 0));
                            e_str_x(a, R_X9, R_X15, (uint32_t)offsetof(RushJitParCall, init_acc));
                        }
                        e_ldr_x(a, R_X9, R_SP, stack_slot_off(&ff, base + 2u, 0));
                        e_str_x(a, R_X9, R_X15, (uint32_t)offsetof(RushJitParCall, fold_env));
                        e_str_x(a, R_X9, R_X15, 128u + (uint32_t)(seq.stage_count * 8u));
                    } else {
                        e_str_x(a, R_XZR, R_X15, (uint32_t)offsetof(RushJitParCall, init_acc));
                        e_str_x(a, R_XZR, R_X15, (uint32_t)offsetof(RushJitParCall, fold_env));
                    }
                    e_add_imm(a, R_X9, R_X15, 128u);
                    e_str_x(a, R_X9, R_X15, (uint32_t)offsetof(RushJitParCall, stage_envs));

                    e_mov(a, R_X0, R_CTX);
                    e_mov(a, R_X1, R_X15);
                    e_call_ptr(a, (const void *)rush_jit_par_pipe_exec);
                    emit_check_ctx_err(&ff);
                    emit_store_scalar_gp(&ff, base, R_X0);
                    break;
                }

                if (ro->kind == JIT_RES_PIPELINE_FOLD || ro->kind == JIT_RES_PIPELINE_SUM ||
                    ro->kind == JIT_RES_PIPELINE_COUNT) {
                    /* Native ARM64 loop for fused range_iter | map* | filter* | fold/sum/count!
                     * pipe_tmp layout: [0]=cur, [8]=end, [16]=step, [24]=acc, [32]=fold_env, [40+]=stage_envs
                     */
                    JitType seq = ro->pipeline_seq;
                    for (size_t k = 0; k < 3; k++) {
                        e_ldr_x(a, R_X9, R_SP, stack_slot_off(&ff, base, k));
                        e_str_x(a, R_X9, R_SP, ff.pipe_tmp_off + (uint32_t)(k * 8u));
                    }
                    for (uint8_t si = 0; si < seq.stage_count; si++) {
                        e_ldr_x(a, R_X9, R_SP, stack_slot_off(&ff, base, 3u + si));
                        e_str_x(a, R_X9, R_SP, ff.pipe_tmp_off + 40u + (uint32_t)(si * 8u));
                    }
                    JitType fold_acc_ty = (ro->kind == JIT_RES_PIPELINE_FOLD)
                        ? plan->specs[ro->fold_spec_id]->arg_types[0]
                        : (ro->kind == JIT_RES_PIPELINE_COUNT ? (JitType){.kind = JIT_INT} : (JitType){.kind = seq.elem_kind});
                    if (ro->kind == JIT_RES_PIPELINE_FOLD) {
                        if (ro->acc_type.kind == JIT_INT && fold_acc_ty.kind == JIT_FLOAT) {
                            emit_load_scalar_gp(&ff, base + 1, R_X9);
                            e_scvtf(a, 0, R_X9);
                            e_str_d(a, 0, R_SP, ff.pipe_tmp_off + 24u);
                        } else {
                            e_ldr_x(a, R_X9, R_SP, stack_slot_off(&ff, base + 1, 0));
                            e_str_x(a, R_X9, R_SP, ff.pipe_tmp_off + 24u);
                        }
                        e_ldr_x(a, R_X9, R_SP, stack_slot_off(&ff, base + 2, 0));
                        e_str_x(a, R_X9, R_SP, ff.pipe_tmp_off + 32u);
                    } else {
                        e_str_x(a, R_XZR, R_SP, ff.pipe_tmp_off + 24u);
                    }

                    /* Validate range bounds once */
                    e_ldr_d(a, 0, R_SP, ff.pipe_tmp_off + 0u);
                    e_ldr_d(a, 1, R_SP, ff.pipe_tmp_off + 8u);
                    e_ldr_d(a, 2, R_SP, ff.pipe_tmp_off + 16u);
                    e_mov(a, R_X0, R_CTX);
                    e_mov_imm64(a, R_X1, sp_s);
                    e_mov_imm64(a, R_X2, sp_e);
                    e_call_ptr(a, (const void *)rush_jit_range_check);
                    emit_check_ctx_err(&ff);

                    size_t l_head = a->len;
                    e_ldr_d(a, 0, R_SP, ff.pipe_tmp_off + 0u);
                    e_ldr_d(a, 1, R_SP, ff.pipe_tmp_off + 8u);
                    e_ldr_d(a, 2, R_SP, ff.pipe_tmp_off + 16u);
                    e_fcmp_zero(a, 2);
                    size_t br_rev = a->len; emit32(a, 0x54000000u | CC_LT);
                    e_fcmp(a, 0, 1);
                    size_t br_done1 = a->len; emit32(a, 0x54000000u | CC_GE);
                    size_t br_go = a->len; emit32(a, 0x14000000u);
                    size_t l_rev = a->len;
                    a->code[br_rev] = 0x54000000u | (((uint32_t)(l_rev - br_rev) & 0x7FFFFu) << 5) | CC_LT;
                    e_fcmp(a, 0, 1);
                    size_t br_done2 = a->len; emit32(a, 0x54000000u | CC_LE);
                    size_t l_body = a->len;
                    a->code[br_go] = 0x14000000u | ((uint32_t)(l_body - br_go) & 0x3FFFFFFu);

                    emit_cancel_check(&ff, sp_s, sp_e, true);
                    emit_fuel_charge(&ff, 1, sp_s, sp_e);

                    e_ldr_d(a, 0, R_SP, ff.pipe_tmp_off + 0u);
                    e_ldr_d(a, 2, R_SP, ff.pipe_tmp_off + 16u);
                    e_fadd(a, 1, 0, 2);
                    e_str_d(a, 1, R_SP, ff.pipe_tmp_off + 0u);
                    e_str_d(a, 0, R_SP, ff.pipe_tmp_off + 112u); /* cur_elem in [112] */

                    JitType cur_elem_ty = {.kind = JIT_FLOAT};
                    size_t filter_skips[JIT_MAX_STAGES];
                    size_t fskip_n = 0;

                    for (uint8_t si = 0; si < seq.stage_count; si++) {
                        const JitPipelineStage *st_i = &seq.stages[si];
                        const JitFuncSpec *stage_sp = plan->specs[st_i->spec_id];
                        e_ldr_x(a, R_X0, R_SP, ff.pipe_tmp_off + 40u + (uint32_t)(si * 8u));
                        if (cur_elem_ty.kind == JIT_FLOAT) e_ldr_d(a, 0, R_SP, ff.pipe_tmp_off + 112u);
                        else e_ldr_x(a, R_X1, R_SP, ff.pipe_tmp_off + 112u);
                        e_bl_spec(a, (uint32_t)st_i->spec_id);
                        emit_check_ctx_err(&ff);
                        if (st_i->kind == PIPE_STAGE_MAP) {
                            cur_elem_ty = stage_sp->return_type;
                            if (cur_elem_ty.kind == JIT_FLOAT) e_str_d(a, 0, R_SP, ff.pipe_tmp_off + 112u);
                            else e_str_x(a, R_X0, R_SP, ff.pipe_tmp_off + 112u);
                        } else {
                            size_t br_skip = a->len; emit32(a, 0xB4000000u | R_X0); /* CBZ x0, l_head */
                            filter_skips[fskip_n++] = br_skip;
                        }
                    }

                    if (ro->kind == JIT_RES_PIPELINE_FOLD) {
                        const JitFuncSpec *fsp = plan->specs[ro->fold_spec_id];
                        int ngp = 1, nfp = 0;
                        if (fsp->arg_types[0].kind == JIT_FLOAT) e_ldr_d(a, nfp++, R_SP, ff.pipe_tmp_off + 24u);
                        else e_ldr_x(a, ngp++, R_SP, ff.pipe_tmp_off + 24u);
                        if (fsp->arg_types[1].kind == JIT_FLOAT) e_ldr_d(a, nfp++, R_SP, ff.pipe_tmp_off + 112u);
                        else e_ldr_x(a, ngp++, R_SP, ff.pipe_tmp_off + 112u);
                        e_ldr_x(a, R_X0, R_SP, ff.pipe_tmp_off + 32u);
                        e_bl_spec(a, (uint32_t)ro->fold_spec_id);
                        emit_check_ctx_err(&ff);
                        if (fsp->return_type.kind == JIT_FLOAT) e_str_d(a, 0, R_SP, ff.pipe_tmp_off + 24u);
                        else e_str_x(a, R_X0, R_SP, ff.pipe_tmp_off + 24u);
                    } else if (ro->kind == JIT_RES_PIPELINE_COUNT) {
                        e_ldr_x(a, R_X9, R_SP, ff.pipe_tmp_off + 24u);
                        e_add_imm(a, R_X9, R_X9, 1);
                        e_str_x(a, R_X9, R_SP, ff.pipe_tmp_off + 24u);
                    } else {
                        /* SUM */
                        if (fold_acc_ty.kind == JIT_FLOAT) {
                            e_ldr_d(a, 0, R_SP, ff.pipe_tmp_off + 24u);
                            e_ldr_d(a, 1, R_SP, ff.pipe_tmp_off + 112u);
                            e_fadd(a, 0, 0, 1);
                            e_str_d(a, 0, R_SP, ff.pipe_tmp_off + 24u);
                        } else {
                            e_ldr_x(a, R_X9, R_SP, ff.pipe_tmp_off + 24u);
                            e_ldr_x(a, R_X10, R_SP, ff.pipe_tmp_off + 112u);
                            e_add(a, R_X9, R_X9, R_X10);
                            e_str_x(a, R_X9, R_SP, ff.pipe_tmp_off + 24u);
                        }
                    }

                    for (size_t fi = 0; fi < fskip_n; fi++) {
                        size_t br = filter_skips[fi];
                        int64_t diff = (int64_t)l_head - (int64_t)br;
                        a->code[br] = 0xB4000000u | (((uint32_t)diff & 0x7FFFFu) << 5) | R_X0;
                    }
                    int64_t bdiff = (int64_t)l_head - (int64_t)a->len;
                    emit32(a, 0x14000000u | ((uint32_t)bdiff & 0x3FFFFFFu));

                    size_t l_done = a->len;
                    a->code[br_done1] = 0x54000000u | (((uint32_t)(l_done - br_done1) & 0x7FFFFu) << 5) | CC_GE;
                    a->code[br_done2] = 0x54000000u | (((uint32_t)(l_done - br_done2) & 0x7FFFFu) << 5) | CC_LE;
                    e_ldr_x(a, R_X9, R_SP, ff.pipe_tmp_off + 24u);
                    emit_store_scalar_gp(&ff, base, R_X9);
                    break;
                }

                RushBuiltinId bid = ro->builtin_id;
                switch (bid) {
                    case BUILTIN_SIN:
                    case BUILTIN_COS:
                    case BUILTIN_POW: {
                        if (st->stack[base].kind == JIT_INT) { emit_load_scalar_gp(&ff, base, R_X9); e_scvtf(a, 0, R_X9); }
                        else emit_load_f64(&ff, base, 0);
                        if (bid == BUILTIN_POW) {
                            if (st->stack[base + 1].kind == JIT_INT) { emit_load_scalar_gp(&ff, base + 1, R_X9); e_scvtf(a, 1, R_X9); }
                            else emit_load_f64(&ff, base + 1, 1);
                            double (*pfn)(double, double) = pow;
                            e_call_ptr(a, (const void *)pfn);
                        } else {
                            double (*sfn)(double) = (bid == BUILTIN_SIN) ? sin : cos;
                            e_call_ptr(a, (const void *)sfn);
                        }
                        emit_store_f64(&ff, base, 0);
                        break;
                    }
                    case BUILTIN_SQRT: {
                        if (st->stack[base].kind == JIT_INT) { emit_load_scalar_gp(&ff, base, R_X9); e_scvtf(a, 0, R_X9); }
                        else emit_load_f64(&ff, base, 0);
                        e_fcmp_zero(a, 0);
                        size_t br = a->len; emit32(a, 0x54000000u | CC_GE);
                        emit_trap_jump(&ff, JIT_ERR_SQRT_NEG, sp_s, sp_e);
                        size_t h = a->len; a->code[br] = 0x54000000u | (((uint32_t)(h - br) & 0x7FFFFu) << 5) | CC_GE;
                        e_fsqrt(a, 0, 0);
                        emit_store_f64(&ff, base, 0);
                        break;
                    }
                    case BUILTIN_ABS:
                    case BUILTIN_FLOOR:
                    case BUILTIN_CEIL:
                    case BUILTIN_ROUND:
                    case BUILTIN_DEG:
                    case BUILTIN_RAD: {
                        if (st->stack[base].kind == JIT_INT) { emit_load_scalar_gp(&ff, base, R_X9); e_scvtf(a, 0, R_X9); }
                        else emit_load_f64(&ff, base, 0);
                        if (bid == BUILTIN_ABS) e_fabs(a, 0, 0);
                        else if (bid == BUILTIN_FLOOR) e_frintm(a, 0, 0);
                        else if (bid == BUILTIN_CEIL) e_frintp(a, 0, 0);
                        else if (bid == BUILTIN_ROUND) e_frinta(a, 0, 0);
                        else if (bid == BUILTIN_DEG) { e_fmov_dconst(a, 1, 3.14159265358979323846 / 180.0); e_fmul(a, 0, 0, 1); }
                        else { e_fmov_dconst(a, 1, 180.0 / 3.14159265358979323846); e_fmul(a, 0, 0, 1); }
                        emit_store_f64(&ff, base, 0);
                        break;
                    }
                    case BUILTIN_MIN:
                    case BUILTIN_MAX: {
                        if (st->stack[base].kind == JIT_INT) { emit_load_scalar_gp(&ff, base, R_X9); e_scvtf(a, 0, R_X9); }
                        else emit_load_f64(&ff, base, 0);
                        if (st->stack[base + 1].kind == JIT_INT) { emit_load_scalar_gp(&ff, base + 1, R_X9); e_scvtf(a, 1, R_X9); }
                        else emit_load_f64(&ff, base + 1, 1);
                        if (bid == BUILTIN_MIN) e_fminnm(a, 0, 0, 1);
                        else e_fmaxnm(a, 0, 0, 1);
                        emit_store_f64(&ff, base, 0);
                        break;
                    }
                    case BUILTIN_CLAMP: {
                        for (size_t i = 0; i < 3; i++) {
                            if (st->stack[base + i].kind == JIT_INT) { emit_load_scalar_gp(&ff, base + i, R_X9); e_scvtf(a, (int)i, R_X9); }
                            else emit_load_f64(&ff, base + i, (int)i);
                        }
                        e_fmaxnm(a, 0, 0, 1);
                        e_fminnm(a, 0, 0, 2);
                        emit_store_f64(&ff, base, 0);
                        break;
                    }
                    case BUILTIN_LERP: {
                        JitType t0 = st->stack[base];
                        if (t0.kind == JIT_FLOAT || t0.kind == JIT_INT) {
                            for (size_t i = 0; i < 3; i++) {
                                if (st->stack[base + i].kind == JIT_INT) { emit_load_scalar_gp(&ff, base + i, R_X9); e_scvtf(a, (int)i, R_X9); }
                                else emit_load_f64(&ff, base + i, (int)i);
                            }
                            e_fsub(a, 1, 1, 0);
                            e_fmadd(a, 0, 1, 2, 0); /* a + (b - a) * t */
                            emit_store_f64(&ff, base, 0);
                        } else {
                            /* NEON lerp: v0 + (v1 - v0) * vt via fsub.2d + dup.2d + fmla.2d */
                            if (st->stack[base + 2].kind == JIT_INT) { emit_load_scalar_gp(&ff, base + 2, R_X9); e_scvtf(a, 4, R_X9); }
                            else emit_load_f64(&ff, base + 2, 4);
                            e_dup_2d0(a, 4, 4);
                            e_ldr_q(a, 0, R_SP, stack_slot_off(&ff, base, 0));
                            e_ldr_q(a, 2, R_SP, stack_slot_off(&ff, base + 1, 0));
                            e_fsub_2d(a, 2, 2, 0);
                            e_fmla_2d(a, 0, 2, 4);
                            e_str_q(a, 0, R_SP, stack_slot_off(&ff, base, 0));
                            if (t0.kind != JIT_VEC2) {
                                e_ldr_q(a, 1, R_SP, stack_slot_off(&ff, base, 2));
                                e_ldr_q(a, 3, R_SP, stack_slot_off(&ff, base + 1, 2));
                                e_fsub_2d(a, 3, 3, 1);
                                e_fmla_2d(a, 1, 3, 4);
                                e_str_q(a, 1, R_SP, stack_slot_off(&ff, base, 2));
                            }
                        }
                        break;
                    }
                    case BUILTIN_SMOOTHSTEP: {
                        for (size_t i = 0; i < 3; i++) {
                            if (st->stack[base + i].kind == JIT_INT) { emit_load_scalar_gp(&ff, base + i, R_X9); e_scvtf(a, (int)i, R_X9); }
                            else emit_load_f64(&ff, base + i, (int)i);
                        }
                        e_fsub(a, 2, 2, 0); /* x - e0 */
                        e_fsub(a, 1, 1, 0); /* e1 - e0 */
                        e_fdiv(a, 0, 2, 1); /* t */
                        e_fmov_dconst(a, 3, 0.0);
                        e_fmov_dconst(a, 4, 1.0);
                        e_fmaxnm(a, 0, 0, 3);
                        e_fminnm(a, 0, 0, 4); /* clamped t in d0 */
                        e_fmov_dconst(a, 3, 3.0);
                        e_fmov_dconst(a, 4, 2.0);
                        /* d3 - d4 * d0 = 3.0 - 2.0*t via fmsub */
                        emit32(a, 0x1F408000u | (0u << 16) | (3u << 10) | (4u << 5) | 1u);
                        e_fmul(a, 0, 0, 0);
                        e_fmul(a, 0, 0, 1);
                        emit_store_f64(&ff, base, 0);
                        break;
                    }
                    case BUILTIN_VEC2:
                    case BUILTIN_VEC3:
                    case BUILTIN_VEC4: {
                        size_t dim = bid == BUILTIN_VEC2 ? 2 : bid == BUILTIN_VEC3 ? 3 : 4;
                        for (size_t i = 0; i < dim; i++) {
                            if (st->stack[base + i].kind == JIT_INT) { emit_load_scalar_gp(&ff, base + i, R_X9); e_scvtf(a, (int)i, R_X9); }
                            else emit_load_f64(&ff, base + i, (int)i);
                        }
                        for (size_t i = 0; i < dim; i++) {
                            e_str_d(a, (int)i, R_SP, stack_slot_off(&ff, base, i));
                        }
                        if (dim == 3) {
                            e_str_x(a, R_XZR, R_SP, stack_slot_off(&ff, base, 3));
                        }
                        break;
                    }
                    case BUILTIN_DOT: {
                        JitType vt = st->stack[base];
                        e_ldr_q(a, 0, R_SP, stack_slot_off(&ff, base, 0));
                        e_ldr_q(a, 2, R_SP, stack_slot_off(&ff, base + 1, 0));
                        e_fmul_2d(a, 0, 0, 2);
                        if (vt.kind == JIT_VEC3) {
                            e_ldr_d(a, 1, R_SP, stack_slot_off(&ff, base, 2));
                            e_ldr_d(a, 3, R_SP, stack_slot_off(&ff, base + 1, 2));
                            e_faddp_d(a, 0, 0);
                            e_fmadd(a, 0, 1, 3, 0); /* a.z * b.z + (a.x*b.x + a.y*b.y) */
                        } else if (vt.kind == JIT_VEC4) {
                            e_ldr_q(a, 1, R_SP, stack_slot_off(&ff, base, 2));
                            e_ldr_q(a, 3, R_SP, stack_slot_off(&ff, base + 1, 2));
                            e_fmla_2d(a, 0, 1, 3);
                            e_faddp_d(a, 0, 0);
                        } else {
                            e_faddp_d(a, 0, 0);
                        }
                        emit_store_f64(&ff, base, 0);
                        break;
                    }
                    case BUILTIN_LENGTH: {
                        JitType vt = st->stack[base];
                        e_ldr_q(a, 0, R_SP, stack_slot_off(&ff, base, 0));
                        e_fmul_2d(a, 0, 0, 0);
                        if (vt.kind == JIT_VEC3) {
                            e_ldr_d(a, 1, R_SP, stack_slot_off(&ff, base, 2));
                            e_faddp_d(a, 0, 0);
                            e_fmadd(a, 0, 1, 1, 0);
                        } else if (vt.kind == JIT_VEC4) {
                            e_ldr_q(a, 1, R_SP, stack_slot_off(&ff, base, 2));
                            e_fmla_2d(a, 0, 1, 1);
                            e_faddp_d(a, 0, 0);
                        } else {
                            e_faddp_d(a, 0, 0);
                        }
                        e_fsqrt(a, 0, 0);
                        emit_store_f64(&ff, base, 0);
                        break;
                    }
                    case BUILTIN_CROSS: {
                        e_ldr_d(a, 0, R_SP, stack_slot_off(&ff, base, 0));
                        e_ldr_d(a, 1, R_SP, stack_slot_off(&ff, base, 1));
                        e_ldr_d(a, 2, R_SP, stack_slot_off(&ff, base, 2));
                        e_ldr_d(a, 3, R_SP, stack_slot_off(&ff, base + 1, 0));
                        e_ldr_d(a, 4, R_SP, stack_slot_off(&ff, base + 1, 1));
                        e_ldr_d(a, 5, R_SP, stack_slot_off(&ff, base + 1, 2));
                        e_fmul(a, 6, 1, 5); e_fnmsub(a, 6, 2, 4, 6); /* y1*z2 - z1*y2 */
                        e_fmul(a, 7, 2, 3); e_fnmsub(a, 7, 0, 5, 7); /* z1*x2 - x1*z2 */
                        e_str_d(a, 6, R_SP, stack_slot_off(&ff, base, 0));
                        e_str_d(a, 7, R_SP, stack_slot_off(&ff, base, 1));
                        e_fmul(a, 6, 0, 4); e_fnmsub(a, 6, 1, 3, 6); /* x1*y2 - y1*x2 */
                        e_str_d(a, 6, R_SP, stack_slot_off(&ff, base, 2));
                        break;
                    }
                    case BUILTIN_RANGE_ITER: {
                        for (size_t i = 0; i < c_argc; i++) {
                            if (st->stack[base + i].kind == JIT_INT) { emit_load_scalar_gp(&ff, base + i, R_X9); e_scvtf(a, (int)i, R_X9); }
                            else emit_load_f64(&ff, base + i, (int)i);
                        }
                        if (c_argc == 2) e_fmov_dconst(a, 2, 1.0);
                        for (size_t i = 0; i < 3; i++) {
                            e_str_d(a, (int)i, R_SP, stack_slot_off(&ff, base, i));
                        }
                        break;
                    }
                    case BUILTIN_MAP:
                    case BUILTIN_FILTER: {
                        /* Copy range [0..3) + prev stages [3..3+k-1] + new closure env at [3+k] */
                        JitType out_seq = st->stack[base]; /* JIT_RANGE or JIT_PIPELINE */
                        size_t prev_stages = (out_seq.kind == JIT_PIPELINE) ? out_seq.stage_count : 0;
                        emit_load_scalar_gp(&ff, base + 1, R_X9);
                        e_str_x(a, R_X9, R_SP, stack_slot_off(&ff, base, 3u + prev_stages));
                        break;
                    }
                    case BUILTIN_INT: {
                        if (st->stack[base].kind == JIT_FLOAT) {
                            emit_load_f64(&ff, base, 0);
                            e_mov(a, R_X0, R_CTX);
                            e_mov_imm64(a, R_X1, sp_s);
                            e_mov_imm64(a, R_X2, sp_e);
                            e_call_ptr(a, (const void *)rush_jit_coerce_f64_to_i64);
                            emit_check_ctx_err(&ff);
                            emit_store_scalar_gp(&ff, base, R_X0);
                        }
                        break;
                    }
                    case BUILTIN_FLOAT: {
                        if (st->stack[base].kind == JIT_INT) {
                            emit_load_scalar_gp(&ff, base, R_X9);
                            e_scvtf(a, 0, R_X9);
                            emit_store_f64(&ff, base, 0);
                        }
                        break;
                    }
                    case BUILTIN_CLZ: {
                        emit_load_scalar_gp(&ff, base, R_X9);
                        e_clz(a, R_X9, R_X9);
                        emit_store_scalar_gp(&ff, base, R_X9);
                        break;
                    }
                    case BUILTIN_CTZ: {
                        emit_load_scalar_gp(&ff, base, R_X9);
                        e_rbit(a, R_X9, R_X9);
                        e_clz(a, R_X9, R_X9);
                        emit_store_scalar_gp(&ff, base, R_X9);
                        break;
                    }
                    case BUILTIN_ARENA: {
                        emit_store_scalar_gp(&ff, base, R_XZR);
                        break;
                    }
                    case BUILTIN_NUM_THREADS: {
                        e_call_ptr(a, (const void *)rush_jit_num_threads);
                        emit_store_scalar_gp(&ff, base, R_X0);
                        break;
                    }
                    default:
                        free(ff.pc_offs);
                        return false;
                }
                break;
            }
            case OP_AWAIT: {
                if (sp->resolved[pc].kind == JIT_RES_AWAIT) {
                    JitType rt = sp->resolved[pc].field_type;
                    emit_load_scalar_gp(&ff, top - 1u, R_X1);
                    e_mov(a, R_X0, R_CTX);
                    e_add_imm(a, R_X2, R_SP, ff.pipe_tmp_off);
                    e_call_ptr(a, (const void *)rush_jit_await);
                    emit_check_ctx_err(&ff);
                    if (rt.kind == JIT_FLOAT) {
                        e_ldr_d(a, 0, R_SP, ff.pipe_tmp_off);
                        emit_store_f64(&ff, top - 1u, 0);
                    } else if (rt.kind == JIT_VEC2 || rt.kind == JIT_VEC3 || rt.kind == JIT_VEC4) {
                        size_t n = rush_jit_type_slots(plan, rt);
                        for (size_t i = 0; i < n; i++) {
                            e_ldr_d(a, 0, R_CTX, (uint32_t)(offsetof(JitCtx, out_vec) + i * 8u));
                            e_str_d(a, 0, R_SP, stack_slot_off(&ff, top - 1u, i));
                        }
                    } else {
                        e_ldr_x(a, R_X9, R_SP, ff.pipe_tmp_off);
                        emit_store_scalar_gp(&ff, top - 1u, R_X9);
                    }
                }
                break;
            }
            case OP_RETURN: {
                JitType rt = sp->return_type;
                if (rt.kind == JIT_FLOAT) {
                    emit_load_f64(&ff, top - 1, 0);
                } else if (rt.kind == JIT_VEC2 || rt.kind == JIT_VEC3 || rt.kind == JIT_VEC4) {
                    size_t n = rush_jit_type_slots(plan, rt);
                    for (size_t i = 0; i < n; i++) {
                        e_ldr_d(a, (int)i, R_SP, stack_slot_off(&ff, top - 1, i));
                    }
                } else {
                    emit_load_scalar_gp(&ff, top - 1, R_X0);
                }
                e_add_imm(a, R_DEPTH, R_DEPTH, 1);
                e_b_fix(a, FIX_ERR_EXIT, 0);
                break;
            }
            default:
                free(ff.pc_offs);
                return false;
        }
    }

    /* Trap block */
    ff.trap_off = a->len;
    e_str_w(a, R_X9, R_CTX, (uint32_t)offsetof(JitCtx, error_code));
    e_str_w(a, R_X10, R_CTX, (uint32_t)offsetof(JitCtx, err_start));
    e_str_w(a, R_X11, R_CTX, (uint32_t)offsetof(JitCtx, err_end));
    e_movz32(a, R_X0, 0, 0);
    e_fmov_dx(a, 0, R_XZR);

    /* Shared epilogue */
    ff.err_exit_off = a->len;
    if (save_fp_hi) e_ldp_d_off(a, 10, 11, R_SP, save_fp_hi_off);
    if (save_fp_lo) e_ldp_d_off(a, 8, 9, R_SP, save_fp_lo_off);
    e_ldp_x_off(a, R_FP, R_LR, R_SP, 0);
    e_ldp_x_off(a, R_ENV, 24, R_SP, 16);
    if (save_gp_hi) {
        e_ldp_x_off(a, 25, 26, R_SP, save_gp_hi_off);
        e_ldp_x_off(a, 27, R_XZR, R_SP, save_gp_hi_off + 16);
    }
    e_add_imm(a, R_SP, R_SP, ff.frame_bytes);
    e_ret(a);

    patch_local_fixups(a, &ff, fix_start);
    free(ff.pc_offs);

    *out_start = fn_start;
    *out_size = a->len - fn_start;
    return true;
}

static void emit_c_abi_prologue(A64Asm *a, uint32_t frame_bytes) {
    e_sub_imm(a, R_SP, R_SP, frame_bytes);
    e_stp_x_off(a, R_FP, R_LR, R_SP, 0);
    e_stp_x_off(a, 19, 20, R_SP, 16);
    e_stp_x_off(a, 21, 22, R_SP, 32);
    e_stp_x_off(a, 23, 24, R_SP, 48);
    e_stp_d_off(a, 8, 9, R_SP, 64);
    e_stp_d_off(a, 10, 11, R_SP, 80);
    e_stp_d_off(a, 12, 13, R_SP, 96);
    e_stp_d_off(a, 14, 15, R_SP, 112);
}

static void emit_c_abi_epilogue(A64Asm *a, uint32_t frame_bytes) {
    e_ldp_d_off(a, 8, 9, R_SP, 64);
    e_ldp_d_off(a, 10, 11, R_SP, 80);
    e_ldp_d_off(a, 12, 13, R_SP, 96);
    e_ldp_d_off(a, 14, 15, R_SP, 112);
    e_ldp_x_off(a, R_FP, R_LR, R_SP, 0);
    e_ldp_x_off(a, 19, 20, R_SP, 16);
    e_ldp_x_off(a, 21, 22, R_SP, 32);
    e_ldp_x_off(a, 23, 24, R_SP, 48);
    e_add_imm(a, R_SP, R_SP, frame_bytes);
    e_ret(a);
}

static void emit_trampoline(A64Asm *a, const JitProgramPlan *plan, JitType main_rt, uint32_t main_spec_id) {
    (void)plan;
    /* C ABI entry: void entry_fn(JitCtx *x0, void *x1, void *x2_out_ret) */
    emit_c_abi_prologue(a, 128u);

    e_mov(a, R_CTX, R_X0);
    e_mov(a, R_ENV, R_X1);
    e_mov(a, 24, R_X2); /* save out_ret in x24 */

    e_ldr_x(a, R_STEPS, R_CTX, (uint32_t)offsetof(JitCtx, steps_rem));
    e_ldr_x(a, R_DEPTH, R_CTX, (uint32_t)offsetof(JitCtx, depth_rem));
    e_ldr_x(a, R_CANCEL, R_CTX, (uint32_t)offsetof(JitCtx, cancel_ptr));

    e_mov(a, R_X0, R_ENV);
    e_bl_spec(a, main_spec_id);

    e_str_x(a, R_STEPS, R_CTX, (uint32_t)offsetof(JitCtx, steps_rem));
    if (main_rt.kind == JIT_FLOAT) {
        e_str_d(a, 0, 24, 0);
    } else if (main_rt.kind == JIT_VEC2 || main_rt.kind == JIT_VEC3 || main_rt.kind == JIT_VEC4) {
        e_str_d(a, 0, R_CTX, (uint32_t)offsetof(JitCtx, out_vec) + 0u);
        e_str_d(a, 1, R_CTX, (uint32_t)offsetof(JitCtx, out_vec) + 8u);
        if (main_rt.kind != JIT_VEC2) e_str_d(a, 2, R_CTX, (uint32_t)offsetof(JitCtx, out_vec) + 16u);
        if (main_rt.kind == JIT_VEC4) e_str_d(a, 3, R_CTX, (uint32_t)offsetof(JitCtx, out_vec) + 24u);
    } else {
        e_str_x(a, R_X0, 24, 0);
    }

    emit_c_abi_epilogue(a, 128u);
}

static size_t emit_spawn_thunk(A64Asm *a, const JitProgramPlan *plan, uint32_t spec_id) {
    /* C ABI: void thunk(JitCtx *x0, void *x1_env, const uint64_t *x2_args, uint64_t *x3_out_ret) */
    size_t start = a->len;
    const JitFuncSpec *tspec = plan->specs[spec_id];
    emit_c_abi_prologue(a, 128u);

    e_mov(a, R_CTX, R_X0);
    e_mov(a, R_X0, R_X1); /* env_ptr for JIT target */
    e_mov(a, R_X9, R_X2); /* arg_slots */
    e_mov(a, 24, R_X3);   /* save out_ret in x24 */

    e_ldr_x(a, R_STEPS, R_CTX, (uint32_t)offsetof(JitCtx, steps_rem));
    e_ldr_x(a, R_DEPTH, R_CTX, (uint32_t)offsetof(JitCtx, depth_rem));
    e_ldr_x(a, R_CANCEL, R_CTX, (uint32_t)offsetof(JitCtx, cancel_ptr));

    int ngp = 1, nfp = 0;
    size_t slot_idx = 0;
    for (size_t i = 0; i < tspec->arg_count; i++) {
        JitType at = tspec->arg_types[i];
        size_t ns = rush_jit_type_slots(plan, at);
        if (at.kind == JIT_FLOAT || at.kind == JIT_VEC2 || at.kind == JIT_VEC3 || at.kind == JIT_VEC4) {
            for (size_t lane = 0; lane < ns; lane++) {
                e_ldr_d(a, nfp++, R_X9, (uint32_t)(slot_idx * 8u));
                slot_idx++;
            }
        } else {
            e_ldr_x(a, ngp++, R_X9, (uint32_t)(slot_idx * 8u));
            slot_idx++;
        }
    }

    e_bl_spec(a, spec_id);

    e_str_x(a, R_STEPS, R_CTX, (uint32_t)offsetof(JitCtx, steps_rem));
    JitType rt = tspec->return_type;
    if (rt.kind == JIT_FLOAT) {
        e_str_d(a, 0, 24, 0);
    } else if (rt.kind == JIT_VEC2 || rt.kind == JIT_VEC3 || rt.kind == JIT_VEC4) {
        e_str_d(a, 0, R_CTX, (uint32_t)offsetof(JitCtx, out_vec) + 0u);
        e_str_d(a, 1, R_CTX, (uint32_t)offsetof(JitCtx, out_vec) + 8u);
        if (rt.kind != JIT_VEC2) e_str_d(a, 2, R_CTX, (uint32_t)offsetof(JitCtx, out_vec) + 16u);
        if (rt.kind == JIT_VEC4) e_str_d(a, 3, R_CTX, (uint32_t)offsetof(JitCtx, out_vec) + 24u);
    } else {
        e_str_x(a, R_X0, 24, 0);
    }

    emit_c_abi_epilogue(a, 128u);
    return start;
}

static size_t emit_combine_thunk(A64Asm *a, const JitProgramPlan *plan, const ParKernelDesc *kd) {
    /* C ABI: void combine(JitCtx *x0, void *x1_env, uint64_t x2_a, uint64_t x3_b, uint64_t *x4_out) */
    size_t start = a->len;
    const JitFuncSpec *fsp = plan->specs[kd->fold_spec_id];
    emit_c_abi_prologue(a, 128u);

    e_mov(a, R_CTX, R_X0);
    e_mov(a, R_X0, R_X1);
    e_mov(a, 24, R_X4);

    e_ldr_x(a, R_STEPS, R_CTX, (uint32_t)offsetof(JitCtx, steps_rem));
    e_ldr_x(a, R_DEPTH, R_CTX, (uint32_t)offsetof(JitCtx, depth_rem));
    e_ldr_x(a, R_CANCEL, R_CTX, (uint32_t)offsetof(JitCtx, cancel_ptr));

    int ngp = 1, nfp = 0;
    if (fsp->arg_types[0].kind == JIT_FLOAT) e_fmov_dx(a, nfp++, R_X2);
    else e_mov(a, ngp++, R_X2);
    if (fsp->arg_types[1].kind == JIT_FLOAT) e_fmov_dx(a, nfp++, R_X3);
    else e_mov(a, ngp++, R_X3);

    e_bl_spec(a, (uint32_t)kd->fold_spec_id);
    e_str_x(a, R_STEPS, R_CTX, (uint32_t)offsetof(JitCtx, steps_rem));
    if (fsp->return_type.kind == JIT_FLOAT) {
        e_str_d(a, 0, 24, 0);
    } else {
        e_str_x(a, R_X0, 24, 0);
    }

    emit_c_abi_epilogue(a, 128u);
    return start;
}

static size_t emit_par_chunk_kernel(A64Asm *a, const JitProgramPlan *plan, const ParKernelDesc *kd) {
    /* C ABI: void par_chunk(JitCtx *x0, const uint64_t *x1_stage_envs, double d0_start, double d1_end, double d2_step, uint64_t *x2_io_acc) */
    size_t start = a->len;
    emit_c_abi_prologue(a, 192u);

    e_mov(a, R_CTX, R_X0);
    e_mov(a, R_ENV, R_X1);
    e_mov(a, 24, R_X2);

    e_ldr_x(a, R_STEPS, R_CTX, (uint32_t)offsetof(JitCtx, steps_rem));
    e_ldr_x(a, R_DEPTH, R_CTX, (uint32_t)offsetof(JitCtx, depth_rem));
    e_ldr_x(a, R_CANCEL, R_CTX, (uint32_t)offsetof(JitCtx, cancel_ptr));

    e_str_d(a, 0, R_SP, 128u); /* cur */
    e_str_d(a, 1, R_SP, 136u); /* end */
    e_str_d(a, 2, R_SP, 144u); /* step */
    e_ldr_x(a, R_X9, 24, 0);
    e_str_x(a, R_X9, R_SP, 152u); /* acc */

    size_t l_head = a->len;
    e_ldr_d(a, 0, R_SP, 128u);
    e_ldr_d(a, 1, R_SP, 136u);
    e_ldr_d(a, 2, R_SP, 144u);
    e_fcmp_zero(a, 2);
    size_t br_rev = a->len; emit32(a, 0x54000000u | CC_LT);
    e_fcmp(a, 0, 1);
    size_t br_done1 = a->len; emit32(a, 0x54000000u | CC_GE);
    size_t br_go = a->len; emit32(a, 0x14000000u);

    size_t l_rev = a->len;
    a->code[br_rev] = 0x54000000u | (((uint32_t)(l_rev - br_rev) & 0x7FFFFu) << 5) | CC_LT;
    e_fcmp(a, 0, 1);
    size_t br_done2 = a->len; emit32(a, 0x54000000u | CC_LE);

    size_t l_body = a->len;
    a->code[br_go] = 0x14000000u | ((uint32_t)(l_body - br_go) & 0x3FFFFFFu);

    /* Fast relaxed cancel check + fuel charge inside chunk loop */
    e_ldrb_w(a, R_X16, R_CANCEL);
    size_t br_cancel = a->len; emit32(a, 0x35000000u | R_X16); /* CBNZ w16, err_cancel */
    e_subs_imm(a, R_STEPS, R_STEPS, 1);
    size_t br_fuel = a->len; emit32(a, 0x54000000u | CC_LT); /* B.LT err_fuel */

    e_ldr_d(a, 0, R_SP, 128u);
    e_ldr_d(a, 2, R_SP, 144u);
    e_fadd(a, 1, 0, 2);
    e_str_d(a, 1, R_SP, 128u);
    e_str_d(a, 0, R_SP, 160u); /* cur_elem */

    JitType seq = kd->pipeline_seq;
    JitType cur_elem_ty = {.kind = JIT_FLOAT};
    size_t filter_skips[JIT_MAX_STAGES];
    size_t fskip_n = 0;
    size_t ctx_err_exits[JIT_MAX_STAGES + 2];
    size_t ctx_err_n = 0;

    for (uint8_t si = 0; si < seq.stage_count; si++) {
        const JitPipelineStage *st_i = &seq.stages[si];
        const JitFuncSpec *stage_sp = plan->specs[st_i->spec_id];
        e_ldr_x(a, R_X0, R_ENV, (uint32_t)(si * 8u));
        if (cur_elem_ty.kind == JIT_FLOAT) e_ldr_d(a, 0, R_SP, 160u);
        else e_ldr_x(a, R_X1, R_SP, 160u);
        e_bl_spec(a, (uint32_t)st_i->spec_id);
        e_ldr_w(a, R_X16, R_CTX, (uint32_t)offsetof(JitCtx, error_code));
        ctx_err_exits[ctx_err_n++] = a->len;
        emit32(a, 0x35000000u | R_X16); /* CBNZ w16, br_exit */

        if (st_i->kind == PIPE_STAGE_MAP) {
            cur_elem_ty = stage_sp->return_type;
            if (cur_elem_ty.kind == JIT_FLOAT) e_str_d(a, 0, R_SP, 160u);
            else e_str_x(a, R_X0, R_SP, 160u);
        } else {
            filter_skips[fskip_n++] = a->len;
            emit32(a, 0xB4000000u | R_X0); /* CBZ x0, l_head */
        }
    }

    if (kd->op_kind == 2u) {
        const JitFuncSpec *fsp = plan->specs[kd->fold_spec_id];
        int ngp = 1, nfp = 0;
        if (fsp->arg_types[0].kind == JIT_FLOAT) e_ldr_d(a, nfp++, R_SP, 152u);
        else e_ldr_x(a, ngp++, R_SP, 152u);
        if (fsp->arg_types[1].kind == JIT_FLOAT) e_ldr_d(a, nfp++, R_SP, 160u);
        else e_ldr_x(a, ngp++, R_SP, 160u);
        e_ldr_x(a, R_X0, R_ENV, (uint32_t)(seq.stage_count * 8u));
        e_bl_spec(a, (uint32_t)kd->fold_spec_id);
        e_ldr_w(a, R_X16, R_CTX, (uint32_t)offsetof(JitCtx, error_code));
        ctx_err_exits[ctx_err_n++] = a->len;
        emit32(a, 0x35000000u | R_X16);
        if (fsp->return_type.kind == JIT_FLOAT) e_str_d(a, 0, R_SP, 152u);
        else e_str_x(a, R_X0, R_SP, 152u);
    } else if (kd->op_kind == 1u) {
        e_ldr_x(a, R_X9, R_SP, 152u);
        e_add_imm(a, R_X9, R_X9, 1u);
        e_str_x(a, R_X9, R_SP, 152u);
    } else {
        JitTypeKind ak = (seq.kind == JIT_RANGE) ? JIT_FLOAT : seq.elem_kind;
        if (ak == JIT_FLOAT) {
            e_ldr_d(a, 0, R_SP, 152u);
            e_ldr_d(a, 1, R_SP, 160u);
            e_fadd(a, 0, 0, 1);
            e_str_d(a, 0, R_SP, 152u);
        } else {
            e_ldr_x(a, R_X9, R_SP, 152u);
            e_ldr_x(a, R_X10, R_SP, 160u);
            e_add(a, R_X9, R_X9, R_X10);
            e_str_x(a, R_X9, R_SP, 152u);
        }
    }

    for (size_t fi = 0; fi < fskip_n; fi++) {
        size_t br = filter_skips[fi];
        int64_t diff = (int64_t)l_head - (int64_t)br;
        a->code[br] = 0xB4000000u | (((uint32_t)diff & 0x7FFFFu) << 5) | R_X0;
    }
    int64_t bdiff = (int64_t)l_head - (int64_t)a->len;
    emit32(a, 0x14000000u | ((uint32_t)bdiff & 0x3FFFFFFu));

    size_t l_done = a->len;
    a->code[br_done1] = 0x54000000u | (((uint32_t)(l_done - br_done1) & 0x7FFFFu) << 5) | CC_GE;
    a->code[br_done2] = 0x54000000u | (((uint32_t)(l_done - br_done2) & 0x7FFFFu) << 5) | CC_LE;
    e_ldr_x(a, R_X9, R_SP, 152u);
    e_str_x(a, R_X9, 24, 0);
    size_t br_ok_exit = a->len; emit32(a, 0x14000000u);

    size_t l_cancel = a->len;
    a->code[br_cancel] = 0x35000000u | (((uint32_t)(l_cancel - br_cancel) & 0x7FFFFu) << 5) | R_X16;
    e_movz32(a, R_X9, (uint16_t)JIT_ERR_CANCEL, 0);
    size_t br_err_common = a->len; emit32(a, 0x14000000u);

    size_t l_fuel = a->len;
    a->code[br_fuel] = 0x54000000u | (((uint32_t)(l_fuel - br_fuel) & 0x7FFFFu) << 5) | CC_LT;
    e_movz32(a, R_X9, (uint16_t)JIT_ERR_FUEL, 0);

    size_t l_err_store = a->len;
    a->code[br_err_common] = 0x14000000u | ((uint32_t)(l_err_store - br_err_common) & 0x3FFFFFFu);
    e_str_w(a, R_X9, R_CTX, (uint32_t)offsetof(JitCtx, error_code));
    e_mov_imm64(a, R_X10, kd->sp_s);
    e_str_w(a, R_X10, R_CTX, (uint32_t)offsetof(JitCtx, err_start));
    e_mov_imm64(a, R_X11, kd->sp_e);
    e_str_w(a, R_X11, R_CTX, (uint32_t)offsetof(JitCtx, err_end));

    size_t l_exit = a->len;
    a->code[br_ok_exit] = 0x14000000u | ((uint32_t)(l_exit - br_ok_exit) & 0x3FFFFFFu);
    for (size_t ei = 0; ei < ctx_err_n; ei++) {
        size_t br = ctx_err_exits[ei];
        a->code[br] = 0x35000000u | (((uint32_t)(l_exit - br) & 0x7FFFFu) << 5) | R_X16;
    }
    e_str_x(a, R_STEPS, R_CTX, (uint32_t)offsetof(JitCtx, steps_rem));
    emit_c_abi_epilogue(a, 192u);
    return start;
}

static void free_asm_bufs(A64Asm *a) {
    free(a->code);
    free(a->fixups);
    free(a->spec_offsets);
    free(a->need_spawn_thunk);
    free(a->spawn_thunk_offs);
    free(a->par_descs);
}

RushJitModule *rush_jit_compile_arm64(JitProgramPlan *plan) {
    A64Asm a = {0};
    a.spec_count = plan->spec_count;
    a.spec_offsets = calloc(plan->spec_count ? plan->spec_count : 1, sizeof(size_t));
    a.need_spawn_thunk = calloc(plan->spec_count ? plan->spec_count : 1, sizeof(bool));
    a.spawn_thunk_offs = calloc(plan->spec_count ? plan->spec_count : 1, sizeof(size_t));

    RushJitCompiledFn *fns = calloc(plan->spec_count + 1, sizeof(RushJitCompiledFn));
    size_t fn_count = 0;

    /* Emit C entry trampoline at offset 0 */
    size_t tramp_start = a.len;
    emit_trampoline(&a, plan, plan->specs[plan->main_spec_id]->return_type, (uint32_t)plan->main_spec_id);
    fns[fn_count++] = (RushJitCompiledFn){
        .spec_id = UINT32_MAX,
        .name = "__rush_jit_entry",
        .code_offset = tramp_start * 4u,
        .code_size = (a.len - tramp_start) * 4u,
    };

    for (size_t i = 0; i < plan->spec_count; i++) {
        size_t start = 0, sz = 0;
        if (!emit_compile_fn(&a, plan, plan->specs[i], &start, &sz)) {
            free_asm_bufs(&a);
            free(fns);
            return NULL;
        }
        a.spec_offsets[i] = start;
        fns[fn_count++] = (RushJitCompiledFn){
            .spec_id = (uint32_t)i,
            .name = plan->specs[i]->chunk->name,
            .code_offset = start * 4u,
            .code_size = sz * 4u,
        };
    }

    for (size_t i = 0; i < plan->spec_count; i++) {
        if (a.need_spawn_thunk[i]) {
            a.spawn_thunk_offs[i] = emit_spawn_thunk(&a, plan, (uint32_t)i);
        }
    }
    for (size_t i = 0; i < a.par_len; i++) {
        if (a.par_descs[i].op_kind == 3u) {
            a.par_descs[i].code_word_off = emit_combine_thunk(&a, plan, &a.par_descs[i]);
        } else {
            a.par_descs[i].code_word_off = emit_par_chunk_kernel(&a, plan, &a.par_descs[i]);
        }
    }

    /* Patch inter-function BL calls (including spawn thunks & par kernels) */
    for (size_t i = 0; i < a.fix_len; i++) {
        Fixup *f = &a.fixups[i];
        if (f->kind != FIX_SPEC_CALL) continue;
        size_t dst = a.spec_offsets[f->target];
        int64_t diff = (int64_t)dst - (int64_t)f->insn_idx;
        a.code[f->insn_idx] = 0x94000000u | ((uint32_t)diff & 0x3FFFFFFu);
    }

    size_t code_bytes = a.len * sizeof(uint32_t);
    size_t map_size = ((code_bytes + 16383u) / 16384u) * 16384u;
    if (map_size == 0) map_size = 16384u;

#if defined(__APPLE__)
    void *mem = mmap(NULL, map_size, PROT_READ | PROT_WRITE | PROT_EXEC, MAP_PRIVATE | MAP_ANON | MAP_JIT, -1, 0);
#else
    void *mem = mmap(NULL, map_size, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANON, -1, 0);
#endif
    if (mem == MAP_FAILED) {
        free_asm_bufs(&a);
        free(fns);
        return NULL;
    }

#if defined(__APPLE__)
    pthread_jit_write_protect_np(0);
#endif
    memcpy(mem, a.code, code_bytes);
#if defined(__APPLE__)
    pthread_jit_write_protect_np(1);
    sys_icache_invalidate(mem, code_bytes);
#else
    mprotect(mem, map_size, PROT_READ | PROT_EXEC);
    __builtin___clear_cache((char *)mem, (char *)mem + code_bytes);
#endif

    RushJitModule *mod = calloc(1, sizeof(RushJitModule));
    mod->plan = plan;
    mod->code_mem = mem;
    mod->code_bytes = code_bytes;
    mod->map_size = map_size;
    mod->fns = fns;
    mod->fn_count = fn_count;
    mod->entry_fn = (void (*)(JitCtx *, void *, void *))mem;

    if (plan->spec_count > 0) {
        mod->spawn_thunk_count = plan->spec_count;
        mod->spawn_thunks = calloc(plan->spec_count, sizeof(void *));
        for (size_t i = 0; i < plan->spec_count; i++) {
            if (a.need_spawn_thunk[i]) {
                mod->spawn_thunks[i] = (uint8_t *)mem + a.spawn_thunk_offs[i] * 4u;
            }
        }
    }
    if (a.par_len > 0) {
        mod->par_kernel_count = a.par_len;
        mod->par_kernels = calloc(a.par_len, sizeof(void *));
        for (size_t i = 0; i < a.par_len; i++) {
            mod->par_kernels[i] = (uint8_t *)mem + a.par_descs[i].code_word_off * 4u;
        }
    }

    free_asm_bufs(&a);
    return mod;
}

void rush_jit_module_free(RushJitModule *mod) {
    if (!mod) return;
    if (mod->code_mem) {
        munmap(mod->code_mem, mod->map_size);
    }
    free(mod->fns);
    free(mod->spawn_thunks);
    free(mod->par_kernels);
    if (mod->plan) {
        rush_jit_plan_free(mod->plan);
    }
    free(mod);
}

#else

RushJitModule *rush_jit_compile_arm64(JitProgramPlan *plan) {
    (void)plan;
    return NULL;
}

#endif /* RUSH_ARCH_ARM64 */
