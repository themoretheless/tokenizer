#include "jit.h"

#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

typedef struct StrBuf {
    char *data;
    size_t len;
    size_t cap;
} StrBuf;

static void sb_printf(StrBuf *sb, const char *fmt, ...) __attribute__((format(printf, 2, 3)));
static void sb_printf(StrBuf *sb, const char *fmt, ...) {
    va_list ap, ap2;
    va_start(ap, fmt);
    va_copy(ap2, ap);
    int n = vsnprintf(NULL, 0, fmt, ap);
    va_end(ap);
    if (n > 0) {
        if (sb->len + (size_t)n + 1 > sb->cap) {
            sb->cap = (sb->cap ? sb->cap * 2 : 512) + (size_t)n;
            sb->data = realloc(sb->data, sb->cap);
        }
        vsnprintf(sb->data + sb->len, (size_t)n + 1, fmt, ap2);
        sb->len += (size_t)n;
    }
    va_end(ap2);
}

static const char *cc_name(uint32_t cond) {
    static const char *const tbl[16] = {
        "eq", "ne", "cs", "cc", "mi", "pl", "vs", "vc",
        "hi", "ls", "ge", "lt", "gt", "le", "al", "nv",
    };
    return tbl[cond & 0xFu];
}

static const char *xname(uint32_t r, bool sp_or_zr) {
    static const char *const xnames[32] = {
        "x0", "x1", "x2", "x3", "x4", "x5", "x6", "x7",
        "x8", "x9", "x10", "x11", "x12", "x13", "x14", "x15",
        "x16", "x17", "x18", "x19", "x20", "x21", "x22", "x23",
        "x24", "x25", "x26", "x27", "x28", "x29", "x30", "xzr",
    };
    r &= 31u;
    if (r == 31 && sp_or_zr) return "sp";
    return xnames[r];
}

static int32_t sext(uint32_t v, int bits) {
    uint32_t mask = 1u << (bits - 1);
    return (int32_t)((v ^ mask) - mask);
}

static void decode_insn(uint32_t w, uint64_t pc, char *out, size_t cap) {
    uint32_t rd = w & 31u;
    uint32_t rn = (w >> 5) & 31u;
    uint32_t ra = (w >> 10) & 31u;
    uint32_t rm = (w >> 16) & 31u;

    if (w == 0xD65F03C0u) { snprintf(out, cap, "ret"); return; }
    if (w == 0xD63F0200u) { snprintf(out, cap, "blr     x16"); return; }

    /* Branches */
    if ((w & 0xFC000000u) == 0x14000000u) {
        int32_t off = sext(w & 0x3FFFFFFu, 26) * 4;
        snprintf(out, cap, "b       0x%llx", (unsigned long long)(pc + off));
        return;
    }
    if ((w & 0xFC000000u) == 0x94000000u) {
        int32_t off = sext(w & 0x3FFFFFFu, 26) * 4;
        snprintf(out, cap, "bl      0x%llx", (unsigned long long)(pc + off));
        return;
    }
    if ((w & 0xFF000010u) == 0x54000000u) {
        int32_t off = sext((w >> 5) & 0x7FFFFu, 19) * 4;
        snprintf(out, cap, "b.%s    0x%llx", cc_name(w & 15u), (unsigned long long)(pc + off));
        return;
    }
    if ((w & 0x7F000000u) == 0x34000000u) {
        bool nz = (w >> 24) & 1u;
        bool is64 = (w >> 31) & 1u;
        int32_t off = sext((w >> 5) & 0x7FFFFu, 19) * 4;
        snprintf(out, cap, "%s    %c%u, 0x%llx", nz ? "cbnz" : "cbz", is64 ? 'x' : 'w', rd, (unsigned long long)(pc + off));
        return;
    }

    /* Acquire byte load (LSE/ARMv8) & unsigned-offset byte load */
    if ((w & 0xFFFFFC00u) == 0x08DFFC00u) {
        snprintf(out, cap, "ldarb   w%u, [%s]", rd, xname(rn, true));
        return;
    }
    if ((w & 0xFFC00000u) == 0x39400000u) {
        uint32_t imm12 = (w >> 10) & 0xFFFu;
        if (imm12 == 0) snprintf(out, cap, "ldrb    w%u, [%s]", rd, xname(rn, true));
        else snprintf(out, cap, "ldrb    w%u, [%s, #%u]", rd, xname(rn, true), imm12);
        return;
    }

    /* NEON 2D */
    if ((w & 0xFFE0FC00u) == 0x4E60D400u) { snprintf(out, cap, "fadd.2d v%u, v%u, v%u", rd, rn, rm); return; }
    if ((w & 0xFFE0FC00u) == 0x4EE0D400u) { snprintf(out, cap, "fsub.2d v%u, v%u, v%u", rd, rn, rm); return; }
    if ((w & 0xFFE0FC00u) == 0x6E60DC00u) { snprintf(out, cap, "fmul.2d v%u, v%u, v%u", rd, rn, rm); return; }
    if ((w & 0xFFE0FC00u) == 0x6E60FC00u) { snprintf(out, cap, "fdiv.2d v%u, v%u, v%u", rd, rn, rm); return; }
    if ((w & 0xFFE0FC00u) == 0x4E60CC00u) { snprintf(out, cap, "fmla.2d v%u, v%u, v%u", rd, rn, rm); return; }
    if ((w & 0xFFFFFC00u) == 0x7E70D800u) { snprintf(out, cap, "faddp.2d d%u, v%u", rd, rn); return; }
    if ((w & 0xFFFFFC00u) == 0x6EE0F800u) { snprintf(out, cap, "fneg.2d v%u, v%u", rd, rn); return; }
    if ((w & 0xFFFFFC00u) == 0x4E080400u) { snprintf(out, cap, "dup.2d  v%u, v%u[0]", rd, rn); return; }

    /* Scalar FMA */
    if ((w & 0xFFE08000u) == 0x1F400000u) { snprintf(out, cap, "fmadd   d%u, d%u, d%u, d%u", rd, rn, rm, ra); return; }
    if ((w & 0xFFE08000u) == 0x1F408000u) { snprintf(out, cap, "fmsub   d%u, d%u, d%u, d%u", rd, rn, rm, ra); return; }
    if ((w & 0xFFE08000u) == 0x1F608000u) { snprintf(out, cap, "fnmsub  d%u, d%u, d%u, d%u", rd, rn, rm, ra); return; }

    /* Scalar FP 2-op / 1-op */
    if ((w & 0xFFE0FC00u) == 0x1E602800u) { snprintf(out, cap, "fadd    d%u, d%u, d%u", rd, rn, rm); return; }
    if ((w & 0xFFE0FC00u) == 0x1E603800u) { snprintf(out, cap, "fsub    d%u, d%u, d%u", rd, rn, rm); return; }
    if ((w & 0xFFE0FC00u) == 0x1E600800u) { snprintf(out, cap, "fmul    d%u, d%u, d%u", rd, rn, rm); return; }
    if ((w & 0xFFE0FC00u) == 0x1E601800u) { snprintf(out, cap, "fdiv    d%u, d%u, d%u", rd, rn, rm); return; }
    if ((w & 0xFFE0FC00u) == 0x1E607800u) { snprintf(out, cap, "fminnm  d%u, d%u, d%u", rd, rn, rm); return; }
    if ((w & 0xFFE0FC00u) == 0x1E606800u) { snprintf(out, cap, "fmaxnm  d%u, d%u, d%u", rd, rn, rm); return; }
    if ((w & 0xFFE0FC1Fu) == 0x1E602000u) { snprintf(out, cap, "fcmp    d%u, d%u", rn, rm); return; }
    if ((w & 0xFFFFFC1Fu) == 0x1E602008u) { snprintf(out, cap, "fcmp    d%u, #0.0", rn); return; }
    if ((w & 0xFFFFFC00u) == 0x1E61C000u) { snprintf(out, cap, "fsqrt   d%u, d%u", rd, rn); return; }
    if ((w & 0xFFFFFC00u) == 0x1E60C000u) { snprintf(out, cap, "fabs    d%u, d%u", rd, rn); return; }
    if ((w & 0xFFFFFC00u) == 0x1E614000u) { snprintf(out, cap, "fneg    d%u, d%u", rd, rn); return; }
    if ((w & 0xFFFFFC00u) == 0x1E664000u) { snprintf(out, cap, "frinta  d%u, d%u", rd, rn); return; }
    if ((w & 0xFFFFFC00u) == 0x1E654000u) { snprintf(out, cap, "frintm  d%u, d%u", rd, rn); return; }
    if ((w & 0xFFFFFC00u) == 0x1E64C000u) { snprintf(out, cap, "frintp  d%u, d%u", rd, rn); return; }
    if ((w & 0xFFFFFC00u) == 0x1E604000u) { snprintf(out, cap, "fmov    d%u, d%u", rd, rn); return; }
    if ((w & 0xFFFFFC00u) == 0x9E670000u) { snprintf(out, cap, "fmov    d%u, %s", rd, xname(rn, false)); return; }
    if ((w & 0xFFFFFC00u) == 0x9E660000u) { snprintf(out, cap, "fmov    %s, d%u", xname(rd, false), rn); return; }
    if ((w & 0xFFFFFC00u) == 0x9E620000u) { snprintf(out, cap, "scvtf   d%u, %s", rd, xname(rn, false)); return; }
    if ((w & 0xFFFFFC00u) == 0x9E780000u) { snprintf(out, cap, "fcvtzs  %s, d%u", xname(rd, false), rn); return; }

    /* GP Arithmetic / Bitops */
    if ((w & 0xFF800000u) == 0x91000000u || (w & 0xFF800000u) == 0xD1000000u ||
        (w & 0xFF800000u) == 0xB1000000u || (w & 0xFF800000u) == 0xF1000000u) {
        bool is_sub = (w >> 30) & 1u;
        bool is_s = (w >> 29) & 1u;
        uint32_t imm = (w >> 10) & 0xFFFu;
        if (is_sub && is_s && rd == 31) {
            snprintf(out, cap, "cmp     %s, #%u", xname(rn, false), imm);
        } else {
            snprintf(out, cap, "%s%s    %s, %s, #%u", is_sub ? "sub" : "add", is_s ? "s" : "",
                     xname(rd, !is_s), xname(rn, true), imm);
        }
        return;
    }
    if ((w & 0xFFE0FC00u) == 0x8B000000u) { snprintf(out, cap, "add     %s, %s, %s", xname(rd, false), xname(rn, false), xname(rm, false)); return; }
    if ((w & 0xFFE0FC00u) == 0xAB000000u) { snprintf(out, cap, "adds    %s, %s, %s", xname(rd, false), xname(rn, false), xname(rm, false)); return; }
    if ((w & 0xFFE0FC00u) == 0xCB000000u) { snprintf(out, cap, "sub     %s, %s, %s", xname(rd, false), xname(rn, false), xname(rm, false)); return; }
    if ((w & 0xFFE0FC00u) == 0xEB000000u) {
        if (rd == 31) snprintf(out, cap, "cmp     %s, %s", xname(rn, false), xname(rm, false));
        else snprintf(out, cap, "subs    %s, %s, %s", xname(rd, false), xname(rn, false), xname(rm, false));
        return;
    }
    if ((w & 0xFFE0FC00u) == 0x9B007C00u) { snprintf(out, cap, "mul     %s, %s, %s", xname(rd, false), xname(rn, false), xname(rm, false)); return; }
    if ((w & 0xFFE0FC00u) == 0x9B407C00u) { snprintf(out, cap, "smulh   %s, %s, %s", xname(rd, false), xname(rn, false), xname(rm, false)); return; }
    if ((w & 0xFFE08000u) == 0x9B008000u) { snprintf(out, cap, "msub    %s, %s, %s, %s", xname(rd, false), xname(rn, false), xname(rm, false), xname(ra, false)); return; }
    if ((w & 0xFFE0FC00u) == 0x9AC00C00u) { snprintf(out, cap, "sdiv    %s, %s, %s", xname(rd, false), xname(rn, false), xname(rm, false)); return; }
    if ((w & 0xFFE0FFE0u) == 0xAA0003E0u) { snprintf(out, cap, "mov     %s, %s", xname(rd, false), xname(rm, false)); return; }
    if ((w & 0xFFE0FC00u) == 0x8A000000u) { snprintf(out, cap, "and     %s, %s, %s", xname(rd, false), xname(rn, false), xname(rm, false)); return; }
    if ((w & 0xFFE0FC00u) == 0xAA000000u) { snprintf(out, cap, "orr     %s, %s, %s", xname(rd, false), xname(rn, false), xname(rm, false)); return; }
    if ((w & 0xFFE0FC00u) == 0xCA000000u) { snprintf(out, cap, "eor     %s, %s, %s", xname(rd, false), xname(rn, false), xname(rm, false)); return; }
    if ((w & 0xFFFFFC00u) == 0xDAC01000u) { snprintf(out, cap, "clz     %s, %s", xname(rd, false), xname(rn, false)); return; }
    if ((w & 0xFFFFFC00u) == 0xDAC00000u) { snprintf(out, cap, "rbit    %s, %s", xname(rd, false), xname(rn, false)); return; }
    if ((w & 0xFFFF0FE0u) == 0x9A9F07E0u) {
        snprintf(out, cap, "cset    %s, %s", xname(rd, false), cc_name(((w >> 12) & 15u) ^ 1u));
        return;
    }
    if ((w & 0x7F800000u) == 0x52800000u || (w & 0x7F800000u) == 0x72800000u) {
        bool is64 = (w >> 31) & 1u;
        bool is_k = (w >> 29) & 1u;
        uint32_t hw = (w >> 21) & 3u;
        uint32_t imm = (w >> 5) & 0xFFFFu;
        snprintf(out, cap, "%s    %c%u, #0x%x, lsl #%u",
                 is_k ? "movk" : "movz", is64 ? 'x' : 'w', rd, imm, hw * 16u);
        return;
    }

    /* Loads / Stores */
    if ((w & 0xFFC00000u) == 0xF9400000u) { snprintf(out, cap, "ldr     %s, [%s, #%u]", xname(rd, false), xname(rn, true), ((w >> 10) & 0xFFFu) * 8u); return; }
    if ((w & 0xFFC00000u) == 0xF9000000u) { snprintf(out, cap, "str     %s, [%s, #%u]", xname(rd, false), xname(rn, true), ((w >> 10) & 0xFFFu) * 8u); return; }
    if ((w & 0xFFC00000u) == 0xFD400000u) { snprintf(out, cap, "ldr     d%u, [%s, #%u]", rd, xname(rn, true), ((w >> 10) & 0xFFFu) * 8u); return; }
    if ((w & 0xFFC00000u) == 0xFD000000u) { snprintf(out, cap, "str     d%u, [%s, #%u]", rd, xname(rn, true), ((w >> 10) & 0xFFFu) * 8u); return; }
    if ((w & 0xFFC00000u) == 0x3DC00000u) { snprintf(out, cap, "ldr     q%u, [%s, #%u]", rd, xname(rn, true), ((w >> 10) & 0xFFFu) * 16u); return; }
    if ((w & 0xFFC00000u) == 0x3D800000u) { snprintf(out, cap, "str     q%u, [%s, #%u]", rd, xname(rn, true), ((w >> 10) & 0xFFFu) * 16u); return; }
    if ((w & 0xFFC00000u) == 0xB9400000u) { snprintf(out, cap, "ldr     w%u, [%s, #%u]", rd, xname(rn, true), ((w >> 10) & 0xFFFu) * 4u); return; }
    if ((w & 0xFFC00000u) == 0xB9000000u) { snprintf(out, cap, "str     w%u, [%s, #%u]", rd, xname(rn, true), ((w >> 10) & 0xFFFu) * 4u); return; }
    if ((w & 0xFFC00000u) == 0xA9000000u || (w & 0xFFC00000u) == 0xA9400000u) {
        bool is_ld = (w >> 22) & 1u;
        int32_t off = sext((w >> 15) & 0x7Fu, 7) * 8;
        snprintf(out, cap, "%s     %s, %s, [%s, #%d]", is_ld ? "ldp" : "stp",
                 xname(rd, false), xname(ra, false), xname(rn, true), off);
        return;
    }
    if ((w & 0xFFC00000u) == 0x6D000000u || (w & 0xFFC00000u) == 0x6D400000u) {
        bool is_ld = (w >> 22) & 1u;
        int32_t off = sext((w >> 15) & 0x7Fu, 7) * 8;
        snprintf(out, cap, "%s     d%u, d%u, [%s, #%d]", is_ld ? "ldp" : "stp", rd, ra, xname(rn, true), off);
        return;
    }

    snprintf(out, cap, ".word   0x%08x", w);
}

char *rush_disasm_arm64(const RushJitModule *mod) {
    if (!mod || !mod->code_mem) return NULL;
    StrBuf sb = {0};
    const uint32_t *words = (const uint32_t *)mod->code_mem;
    for (size_t f = 0; f < mod->fn_count; f++) {
        const RushJitCompiledFn *fn = &mod->fns[f];
        sb_printf(&sb, "; fn %s (spec %u, %zu bytes)\n", fn->name, fn->spec_id, fn->code_size);
        size_t wstart = fn->code_offset / 4u;
        size_t wcount = fn->code_size / 4u;
        for (size_t i = 0; i < wcount; i++) {
            char line[128];
            uint64_t addr = (uint64_t)((wstart + i) * 4u);
            decode_insn(words[wstart + i], addr, line, sizeof(line));
            sb_printf(&sb, "  %04llx:  %08x   %s\n", (unsigned long long)addr, words[wstart + i], line);
        }
        sb_printf(&sb, "\n");
    }
    return sb.data;
}
