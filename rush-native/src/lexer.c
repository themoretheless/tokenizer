#include "lexer.h"

#include <ctype.h>
#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#if RUSH_ARCH_ARM64
static inline uint64_t neon_movemask_16(uint8x16_t cmp) {
    /* Each byte of cmp is 0xFF or 0x00 -> nibble 0x8 or 0x0 per byte in a 64-bit word. */
    uint8x8_t nib = vshrn_n_u16(vreinterpretq_u16_u8(cmp), 4);
    uint64_t mask = vget_lane_u64(vreinterpret_u64_u8(nib), 0);
    return mask & 0x8888888888888888ULL;
}
#endif

size_t rush_simd_skip_ascii_ws(const char *src, size_t len, size_t pos) {
#if RUSH_ARCH_ARM64
    uint8x16_t vsp = vdupq_n_u8(' ');
    uint8x16_t vtab = vdupq_n_u8('\t');
    while (pos + 16 <= len) {
        uint8x16_t v = vld1q_u8((const uint8_t *)(src + pos));
        uint8x16_t is_ws = vorrq_u8(vceqq_u8(v, vsp), vceqq_u8(v, vtab));
        uint64_t non_ws = neon_movemask_16(vmvnq_u8(is_ws));
        if (non_ws != 0) {
            return pos + (size_t)(__builtin_ctzll(non_ws) >> 2);
        }
        pos += 16;
    }
#elif RUSH_ARCH_X64
    __m256i vsp = _mm256_set1_epi8(' ');
    __m256i vtab = _mm256_set1_epi8('\t');
    while (pos + 32 <= len) {
        __m256i v = _mm256_loadu_si256((const __m256i *)(const void *)(src + pos));
        __m256i is_ws = _mm256_or_si256(_mm256_cmpeq_epi8(v, vsp), _mm256_cmpeq_epi8(v, vtab));
        uint32_t non_ws = ~(uint32_t)_mm256_movemask_epi8(is_ws);
        if (non_ws != 0) {
            return pos + (size_t)_tzcnt_u32(non_ws);
        }
        pos += 32;
    }
#endif
    while (pos < len && (src[pos] == ' ' || src[pos] == '\t')) {
        pos++;
    }
    return pos;
}

size_t rush_simd_find_line_break(const char *src, size_t len, size_t pos) {
#if RUSH_ARCH_ARM64
    uint8x16_t vlf = vdupq_n_u8('\n');
    uint8x16_t vcr = vdupq_n_u8('\r');
    while (pos + 16 <= len) {
        uint8x16_t v = vld1q_u8((const uint8_t *)(src + pos));
        uint8x16_t hit = vorrq_u8(vceqq_u8(v, vlf), vceqq_u8(v, vcr));
        uint64_t mask = neon_movemask_16(hit);
        if (mask != 0) {
            return pos + (size_t)(__builtin_ctzll(mask) >> 2);
        }
        pos += 16;
    }
#elif RUSH_ARCH_X64
    __m256i vlf = _mm256_set1_epi8('\n');
    __m256i vcr = _mm256_set1_epi8('\r');
    while (pos + 32 <= len) {
        __m256i v = _mm256_loadu_si256((const __m256i *)(const void *)(src + pos));
        __m256i hit = _mm256_or_si256(_mm256_cmpeq_epi8(v, vlf), _mm256_cmpeq_epi8(v, vcr));
        uint32_t mask = (uint32_t)_mm256_movemask_epi8(hit);
        if (mask != 0) {
            return pos + (size_t)_tzcnt_u32(mask);
        }
        pos += 32;
    }
#endif
    while (pos < len && src[pos] != '\n' && src[pos] != '\r') {
        pos++;
    }
    return pos;
}

size_t rush_simd_scan_plain_string(const char *src, size_t len, size_t pos, char quote) {
#if RUSH_ARCH_ARM64
    uint8x16_t vq = vdupq_n_u8((uint8_t)quote);
    uint8x16_t vbs = vdupq_n_u8('\\');
    uint8x16_t vob = vdupq_n_u8('{');
    uint8x16_t vlf = vdupq_n_u8('\n');
    uint8x16_t vcr = vdupq_n_u8('\r');
    while (pos + 16 <= len) {
        uint8x16_t v = vld1q_u8((const uint8_t *)(src + pos));
        uint8x16_t hit = vorrq_u8(
            vorrq_u8(vceqq_u8(v, vq), vceqq_u8(v, vbs)),
            vorrq_u8(vceqq_u8(v, vob), vorrq_u8(vceqq_u8(v, vlf), vceqq_u8(v, vcr)))
        );
        uint64_t mask = neon_movemask_16(hit);
        if (mask != 0) {
            return pos + (size_t)(__builtin_ctzll(mask) >> 2);
        }
        pos += 16;
    }
#elif RUSH_ARCH_X64
    __m256i vq = _mm256_set1_epi8(quote);
    __m256i vbs = _mm256_set1_epi8('\\');
    __m256i vob = _mm256_set1_epi8('{');
    __m256i vlf = _mm256_set1_epi8('\n');
    __m256i vcr = _mm256_set1_epi8('\r');
    while (pos + 32 <= len) {
        __m256i v = _mm256_loadu_si256((const __m256i *)(const void *)(src + pos));
        __m256i hit = _mm256_or_si256(
            _mm256_or_si256(_mm256_cmpeq_epi8(v, vq), _mm256_cmpeq_epi8(v, vbs)),
            _mm256_or_si256(
                _mm256_cmpeq_epi8(v, vob),
                _mm256_or_si256(_mm256_cmpeq_epi8(v, vlf), _mm256_cmpeq_epi8(v, vcr))
            )
        );
        uint32_t mask = (uint32_t)_mm256_movemask_epi8(hit);
        if (mask != 0) {
            return pos + (size_t)_tzcnt_u32(mask);
        }
        pos += 32;
    }
#endif
    while (pos < len) {
        char c = src[pos];
        if (c == quote || c == '\\' || c == '{' || c == '\n' || c == '\r') {
            break;
        }
        pos++;
    }
    return pos;
}

size_t rush_simd_skip_ident_continue(const char *src, size_t len, size_t pos) {
#if RUSH_ARCH_ARM64
    uint8x16_t va = vdupq_n_u8('a'), vz = vdupq_n_u8('z');
    uint8x16_t vA = vdupq_n_u8('A'), vZ = vdupq_n_u8('Z');
    uint8x16_t v0 = vdupq_n_u8('0'), v9 = vdupq_n_u8('9');
    uint8x16_t vu = vdupq_n_u8('_');
    while (pos + 16 <= len) {
        uint8x16_t v = vld1q_u8((const uint8_t *)(src + pos));
        uint8x16_t lo = vandq_u8(vcgeq_u8(v, va), vcleq_u8(v, vz));
        uint8x16_t hi = vandq_u8(vcgeq_u8(v, vA), vcleq_u8(v, vZ));
        uint8x16_t dg = vandq_u8(vcgeq_u8(v, v0), vcleq_u8(v, v9));
        uint8x16_t ok = vorrq_u8(vorrq_u8(lo, hi), vorrq_u8(dg, vceqq_u8(v, vu)));
        uint64_t stop = neon_movemask_16(vmvnq_u8(ok));
        if (stop != 0) {
            return pos + (size_t)(__builtin_ctzll(stop) >> 2);
        }
        pos += 16;
    }
#elif RUSH_ARCH_X64
    __m256i v0 = _mm256_set1_epi8('0' - 1), v9 = _mm256_set1_epi8('9' + 1);
    __m256i vA = _mm256_set1_epi8('A' - 1), vZ = _mm256_set1_epi8('Z' + 1);
    __m256i va = _mm256_set1_epi8('a' - 1), vz = _mm256_set1_epi8('z' + 1);
    __m256i vu = _mm256_set1_epi8('_');
    __m256i neg_stop = _mm256_setzero_si256();
    while (pos + 32 <= len) {
        __m256i v = _mm256_loadu_si256((const __m256i *)(const void *)(src + pos));
        /* Keep ASCII only (signed > 0) and match [0-9A-Za-z_] */
        __m256i pos_byte = _mm256_cmpgt_epi8(v, neg_stop);
        __m256i lo = _mm256_and_si256(_mm256_cmpgt_epi8(v, va), _mm256_cmpgt_epi8(vz, v));
        __m256i hi = _mm256_and_si256(_mm256_cmpgt_epi8(v, vA), _mm256_cmpgt_epi8(vZ, v));
        __m256i dg = _mm256_and_si256(_mm256_cmpgt_epi8(v, v0), _mm256_cmpgt_epi8(v9, v));
        __m256i ok = _mm256_and_si256(
            pos_byte,
            _mm256_or_si256(_mm256_or_si256(lo, hi), _mm256_or_si256(dg, _mm256_cmpeq_epi8(v, vu)))
        );
        uint32_t stop = ~(uint32_t)_mm256_movemask_epi8(ok);
        if (stop != 0) {
            return pos + (size_t)_tzcnt_u32(stop);
        }
        pos += 32;
    }
#endif
    while (pos < len) {
        unsigned char c = (unsigned char)src[pos];
        if ((c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z') || (c >= '0' && c <= '9') || c == '_') {
            pos++;
        } else {
            break;
        }
    }
    return pos;
}

typedef struct LexerState {
    const char *src;
    size_t len;
    size_t pos;
    RushInterner *interner;
    RushTokenStream *out;
    char **out_error;
    uint32_t *out_err_pos;
    int group_depth; /* (), [] ignore indentation/newlines */
    int indent_stack[128];
    int indent_top;
    int brace_col[128];
    int brace_top;
    bool line_is_block_hdr;
    bool last_was_colon;
    bool line_had_tok;
} LexerState;

static void emit_tok(LexerState *lx, RushToken tok) {
    if (lx->out->count == lx->out->cap) {
        size_t next = lx->out->cap ? lx->out->cap * 2 : 128;
        lx->out->tokens = realloc(lx->out->tokens, next * sizeof(RushToken));
        lx->out->cap = next;
    }
    lx->out->tokens[lx->out->count++] = tok;
}

static void emit_simple(LexerState *lx, RushTokKind kind, uint32_t start, uint32_t end) {
    emit_tok(lx, (RushToken){.kind = kind, .start = start, .end = end});
}

static bool fail_lex(LexerState *lx, uint32_t pos, const char *msg) {
    if (lx->out_error && !*lx->out_error) {
        *lx->out_error = strdup(msg);
    }
    if (lx->out_err_pos) {
        *lx->out_err_pos = pos;
    }
    return false;
}

static bool is_ident_start_byte(unsigned char c) {
    return (c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z') || c == '_' || c == '$' || c >= 0x80;
}

static bool is_ident_cont_byte(unsigned char c) {
    return (c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z') || (c >= '0' && c <= '9') || c == '_' ||
           c >= 0x80;
}

static RushTokKind classify_keyword(const char *s, size_t len) {
    switch (len) {
        case 2:
            if (memcmp(s, "fn", 2) == 0) return TOK_KW_FN;
            if (memcmp(s, "if", 2) == 0) return TOK_KW_IF;
            if (memcmp(s, "in", 2) == 0) return TOK_KW_IN;
            if (memcmp(s, "or", 2) == 0) return TOK_KW_OR;
            break;
        case 3:
            if (memcmp(s, "let", 3) == 0) return TOK_KW_LET;
            if (memcmp(s, "mut", 3) == 0) return TOK_KW_MUT;
            if (memcmp(s, "for", 3) == 0) return TOK_KW_FOR;
            if (memcmp(s, "and", 3) == 0) return TOK_KW_AND;
            if (memcmp(s, "not", 3) == 0) return TOK_KW_NOT;
            break;
        case 4:
            if (memcmp(s, "else", 4) == 0) return TOK_KW_ELSE;
            if (memcmp(s, "true", 4) == 0) return TOK_KW_TRUE;
            if (memcmp(s, "null", 4) == 0) return TOK_KW_NULL;
            if (memcmp(s, "enum", 4) == 0) return TOK_KW_ENUM;
            if (memcmp(s, "type", 4) == 0) return TOK_KW_TYPE;
            if (memcmp(s, "when", 4) == 0) return TOK_KW_WHEN;
            break;
        case 5:
            if (memcmp(s, "async", 5) == 0) return TOK_KW_ASYNC;
            if (memcmp(s, "await", 5) == 0) return TOK_KW_AWAIT;
            if (memcmp(s, "spawn", 5) == 0) return TOK_KW_SPAWN;
            if (memcmp(s, "const", 5) == 0) return TOK_KW_CONST;
            if (memcmp(s, "while", 5) == 0) return TOK_KW_WHILE;
            if (memcmp(s, "break", 5) == 0) return TOK_KW_BREAK;
            if (memcmp(s, "false", 5) == 0) return TOK_KW_FALSE;
            if (memcmp(s, "match", 5) == 0) return TOK_KW_MATCH;
            break;
        case 6:
            if (memcmp(s, "return", 6) == 0) return TOK_KW_RETURN;
            if (memcmp(s, "struct", 6) == 0) return TOK_KW_STRUCT;
            if (memcmp(s, "region", 6) == 0) return TOK_KW_REGION;
            if (memcmp(s, "import", 6) == 0) return TOK_KW_IMPORT;
            break;
        case 7:
            if (memcmp(s, "foreach", 7) == 0) return TOK_KW_FOR;
            break;
        case 8:
            if (memcmp(s, "continue", 8) == 0) return TOK_KW_CONTINUE;
            break;
        default:
            break;
    }
    return TOK_IDENT;
}

static bool skip_block_comment(LexerState *lx) {
    lx->pos += 2;
    while (lx->pos + 1 < lx->len) {
        if (lx->src[lx->pos] == '*' && lx->src[lx->pos + 1] == '/') {
            lx->pos += 2;
            return true;
        }
        lx->pos++;
    }
    return fail_lex(lx, (uint32_t)lx->pos, "Unterminated block comment");
}

static bool lex_expr_tokens(LexerState *lx, bool stop_on_interp_brace);

static bool append_utf8(char **buf, size_t *len, size_t *cap, uint32_t cp) {
    char tmp[4];
    size_t n = 0;
    if (cp <= 0x7Fu) {
        tmp[0] = (char)cp;
        n = 1;
    } else if (cp <= 0x7FFu) {
        tmp[0] = (char)(0xC0u | (cp >> 6));
        tmp[1] = (char)(0x80u | (cp & 0x3Fu));
        n = 2;
    } else if (cp <= 0xFFFFu) {
        if (cp >= 0xD800u && cp <= 0xDFFFu) {
            return false;
        }
        tmp[0] = (char)(0xE0u | (cp >> 12));
        tmp[1] = (char)(0x80u | ((cp >> 6) & 0x3Fu));
        tmp[2] = (char)(0x80u | (cp & 0x3Fu));
        n = 3;
    } else if (cp <= 0x10FFFFu) {
        tmp[0] = (char)(0xF0u | (cp >> 18));
        tmp[1] = (char)(0x80u | ((cp >> 12) & 0x3Fu));
        tmp[2] = (char)(0x80u | ((cp >> 6) & 0x3Fu));
        tmp[3] = (char)(0x80u | (cp & 0x3Fu));
        n = 4;
    } else {
        return false;
    }
    if (*len + n + 1 > *cap) {
        *cap = (*cap ? *cap * 2 : 32) + n;
        *buf = realloc(*buf, *cap);
    }
    memcpy(*buf + *len, tmp, n);
    *len += n;
    (*buf)[*len] = '\0';
    return true;
}

static bool lex_string(LexerState *lx) {
    uint32_t tok_start = (uint32_t)lx->pos;
    char quote = lx->src[lx->pos++];
    char *buf = malloc(32);
    size_t blen = 0, bcap = 32;
    buf[0] = '\0';
    bool has_interp = false;

    for (;;) {
        size_t chunk_end = rush_simd_scan_plain_string(lx->src, lx->len, lx->pos, quote);
        if (chunk_end > lx->pos) {
            size_t seg = chunk_end - lx->pos;
            if (blen + seg + 1 > bcap) {
                bcap = (blen + seg + 1) * 2;
                buf = realloc(buf, bcap);
            }
            memcpy(buf + blen, lx->src + lx->pos, seg);
            blen += seg;
            buf[blen] = '\0';
            lx->pos = chunk_end;
        }
        if (lx->pos >= lx->len || lx->src[lx->pos] == '\n' || lx->src[lx->pos] == '\r') {
            free(buf);
            return fail_lex(lx, tok_start, "Unterminated string literal");
        }
        char c = lx->src[lx->pos++];
        if (c == quote) {
            const char *interned = rush_intern_n(lx->interner, buf, blen);
            free(buf);
            emit_tok(
                lx,
                (RushToken){
                    .kind = has_interp ? TOK_STR_PART : TOK_STR,
                    .start = tok_start,
                    .end = (uint32_t)lx->pos,
                    .text = interned,
                    .text_len = (uint32_t)blen,
                }
            );
            return true;
        }
        if (c == '\\') {
            if (lx->pos >= lx->len) {
                free(buf);
                return fail_lex(lx, tok_start, "Unterminated string escape");
            }
            char esc = lx->src[lx->pos++];
            char decoded = 0;
            switch (esc) {
                case 'n': decoded = '\n'; break;
                case 'r': decoded = '\r'; break;
                case 't': decoded = '\t'; break;
                case '\\': decoded = '\\'; break;
                case '\'': decoded = '\''; break;
                case '"': decoded = '"'; break;
                case '{': decoded = '{'; break;
                case '}': decoded = '}'; break;
                case '0': decoded = '\0'; break;
                case 'u': {
                    if (lx->pos >= lx->len || lx->src[lx->pos] != '{') {
                        free(buf);
                        return fail_lex(lx, (uint32_t)lx->pos, "Invalid unicode escape");
                    }
                    lx->pos++;
                    uint32_t cp = 0;
                    int digits = 0;
                    while (lx->pos < lx->len && lx->src[lx->pos] != '}') {
                        char hc = lx->src[lx->pos++];
                        uint32_t d;
                        if (hc >= '0' && hc <= '9') d = (uint32_t)(hc - '0');
                        else if (hc >= 'a' && hc <= 'f') d = (uint32_t)(hc - 'a' + 10);
                        else if (hc >= 'A' && hc <= 'F') d = (uint32_t)(hc - 'A' + 10);
                        else {
                            free(buf);
                            return fail_lex(lx, (uint32_t)lx->pos, "Invalid unicode escape");
                        }
                        cp = (cp << 4) | d;
                        digits++;
                        if (digits > 6) {
                            free(buf);
                            return fail_lex(lx, (uint32_t)lx->pos, "Invalid unicode escape");
                        }
                    }
                    if (digits == 0 || lx->pos >= lx->len || lx->src[lx->pos] != '}') {
                        free(buf);
                        return fail_lex(lx, (uint32_t)lx->pos, "Invalid unicode escape");
                    }
                    lx->pos++;
                    if (!append_utf8(&buf, &blen, &bcap, cp)) {
                        free(buf);
                        return fail_lex(lx, (uint32_t)lx->pos, "Invalid unicode scalar");
                    }
                    continue;
                }
                default:
                    free(buf);
                    return fail_lex(lx, (uint32_t)lx->pos, "Unsupported string escape");
            }
            if (blen + 2 > bcap) {
                bcap *= 2;
                buf = realloc(buf, bcap);
            }
            buf[blen++] = decoded;
            buf[blen] = '\0';
            continue;
        }
        if (c == '{') {
            has_interp = true;
            const char *interned = rush_intern_n(lx->interner, buf, blen);
            emit_tok(
                lx,
                (RushToken){
                    .kind = TOK_STR_PART,
                    .start = tok_start,
                    .end = (uint32_t)lx->pos,
                    .text = interned,
                    .text_len = (uint32_t)blen,
                }
            );
            blen = 0;
            buf[0] = '\0';
            emit_simple(lx, TOK_INTERP_START, (uint32_t)(lx->pos - 1), (uint32_t)lx->pos);
            int saved_group = lx->group_depth;
            lx->group_depth = 1;
            if (!lex_expr_tokens(lx, true)) {
                free(buf);
                return false;
            }
            lx->group_depth = saved_group;
            emit_simple(lx, TOK_INTERP_END, (uint32_t)(lx->pos - 1), (uint32_t)lx->pos);
            tok_start = (uint32_t)lx->pos;
        }
    }
}

static bool lex_number(LexerState *lx) {
    uint32_t start = (uint32_t)lx->pos;
    if (lx->src[lx->pos] == '0' && lx->pos + 1 < lx->len &&
        (lx->src[lx->pos + 1] == 'x' || lx->src[lx->pos + 1] == 'X')) {
        lx->pos += 2;
        uint64_t acc = 0;
        size_t digits = 0;
        while (lx->pos < lx->len) {
            char c = lx->src[lx->pos];
            if (c == '_') {
                lx->pos++;
                continue;
            }
            uint64_t d;
            if (c >= '0' && c <= '9') d = (uint64_t)(c - '0');
            else if (c >= 'a' && c <= 'f') d = (uint64_t)(c - 'a' + 10);
            else if (c >= 'A' && c <= 'F') d = (uint64_t)(c - 'A' + 10);
            else break;
            acc = (acc << 4) | d;
            digits++;
            lx->pos++;
        }
        if (digits == 0) {
            return fail_lex(lx, start, "Invalid hexadecimal integer");
        }
        if (lx->pos + 3 <= lx->len && memcmp(lx->src + lx->pos, "i64", 3) == 0) {
            lx->pos += 3;
        } else if (lx->pos < lx->len && lx->src[lx->pos] == 'i') {
            lx->pos++;
        }
        emit_tok(
            lx,
            (RushToken){
                .kind = TOK_INT,
                .start = start,
                .end = (uint32_t)lx->pos,
                .int_val = (int64_t)acc,
            }
        );
        return true;
    }

    char buf[128];
    size_t blen = 0;
    bool is_float = false;
    while (lx->pos < lx->len) {
        char c = lx->src[lx->pos];
        if (c == '_') {
            lx->pos++;
            continue;
        }
        if (c >= '0' && c <= '9') {
            if (blen + 1 < sizeof(buf)) {
                buf[blen++] = c;
            }
            lx->pos++;
        } else if (c == '.' && lx->pos + 1 < lx->len && isdigit((unsigned char)lx->src[lx->pos + 1])) {
            is_float = true;
            if (blen + 1 < sizeof(buf)) {
                buf[blen++] = c;
            }
            lx->pos++;
        } else if (c == 'e' || c == 'E') {
            is_float = true;
            if (blen + 1 < sizeof(buf)) {
                buf[blen++] = c;
            }
            lx->pos++;
            if (lx->pos < lx->len && (lx->src[lx->pos] == '+' || lx->src[lx->pos] == '-')) {
                if (blen + 1 < sizeof(buf)) {
                    buf[blen++] = lx->src[lx->pos];
                }
                lx->pos++;
            }
        } else {
            break;
        }
    }
    buf[blen] = '\0';

    bool force_int = false;
    if (lx->pos + 3 <= lx->len && memcmp(lx->src + lx->pos, "i64", 3) == 0) {
        force_int = true;
        lx->pos += 3;
    } else if (lx->pos < lx->len && lx->src[lx->pos] == 'i' &&
               (lx->pos + 1 >= lx->len || !is_ident_cont_byte((unsigned char)lx->src[lx->pos + 1]))) {
        force_int = true;
        lx->pos++;
    }

    if (force_int) {
        if (is_float) {
            return fail_lex(lx, start, "Integer suffix not valid on decimal literal");
        }
        char *endp = NULL;
        unsigned long long uv = strtoull(buf, &endp, 10);
        emit_tok(
            lx,
            (RushToken){
                .kind = TOK_INT,
                .start = start,
                .end = (uint32_t)lx->pos,
                .int_val = (int64_t)uv,
            }
        );
        return true;
    }

    double dv = strtod(buf, NULL);
    /* In Rush, undecorated numbers behave as float numbers (Number(f64)) while integer literals may also be used in int contexts. */
    emit_tok(
        lx,
        (RushToken){
            .kind = is_float ? TOK_FLOAT : TOK_FLOAT,
            .start = start,
            .end = (uint32_t)lx->pos,
            .float_val = dv,
            .int_val = is_float ? 0 : strtoll(buf, NULL, 10),
            .text_len = is_float ? 0u : 1u, /* tag: 1 means literal has no decimal/exp */
        }
    );
    return true;
}

static bool handle_newline_and_indent(LexerState *lx) {
    uint32_t nl_start = (uint32_t)lx->pos;
    if (lx->src[lx->pos] == '\r') {
        lx->pos++;
    }
    if (lx->pos < lx->len && lx->src[lx->pos] == '\n') {
        lx->pos++;
    }
    if (lx->group_depth > 0) {
        return true;
    }

    /* Consume blank/comment lines while counting spaces on the next non-blank line */
    size_t scan = lx->pos;
    int col = 0;
    for (;;) {
        size_t ws_start = scan;
        scan = rush_simd_skip_ascii_ws(lx->src, lx->len, scan);
        for (size_t i = ws_start; i < scan; i++) {
            if (lx->src[i] == '\t') {
                return fail_lex(lx, (uint32_t)i, "Tabs are not allowed in indentation");
            }
        }
        col = (int)(scan - ws_start);
        if (scan >= lx->len) {
            break;
        }
        if (lx->src[scan] == '/' && scan + 1 < lx->len && lx->src[scan + 1] == '/') {
            scan = rush_simd_find_line_break(lx->src, lx->len, scan + 2);
            if (scan < lx->len && lx->src[scan] == '\r') scan++;
            if (scan < lx->len && lx->src[scan] == '\n') scan++;
            continue;
        }
        if (lx->src[scan] == '\r' || lx->src[scan] == '\n') {
            if (lx->src[scan] == '\r') scan++;
            if (scan < lx->len && lx->src[scan] == '\n') scan++;
            continue;
        }
        break;
    }

    lx->pos = scan;

    /* Check if next token closes a brace block or continues a pipeline/operator expression */
    char next_ch = (scan < lx->len) ? lx->src[scan] : '\0';
    bool next_is_binary_cont = (next_ch == '|' && !(scan + 1 < lx->len && lx->src[scan + 1] == '|')) ||
                               (next_ch == '.');

    int cur_indent = lx->indent_stack[lx->indent_top];
    if (lx->brace_top > 0) {
        int bcol = lx->brace_col[lx->brace_top - 1];
        if (bcol < 0 && next_ch != '}') {
            lx->brace_col[lx->brace_top - 1] = col;
            bcol = col;
        }
        if (bcol > cur_indent) {
            cur_indent = bcol;
        }
    }
    bool can_indent = lx->line_is_block_hdr || lx->last_was_colon;
    if (col > cur_indent) {
        if (can_indent && !next_is_binary_cont && next_ch != '{' && next_ch != '}') {
            if (lx->indent_top + 1 >= 128) {
                return fail_lex(lx, nl_start, "Indentation too deep");
            }
            lx->indent_stack[++lx->indent_top] = col;
            emit_simple(lx, TOK_INDENT, nl_start, (uint32_t)scan);
        }
        /* else: expression continuation line — suppress TOK_NEWLINE and TOK_INDENT */
        lx->line_is_block_hdr = false;
        lx->last_was_colon = false;
        lx->line_had_tok = false;
        return true;
    }

    if (lx->line_had_tok && !next_is_binary_cont) {
        emit_simple(lx, TOK_NEWLINE, nl_start, nl_start + 1);
    }

    while (col < lx->indent_stack[lx->indent_top]) {
        lx->indent_top--;
        emit_simple(lx, TOK_DEDENT, (uint32_t)scan, (uint32_t)scan);
    }
    if (lx->brace_top == 0 && col != lx->indent_stack[lx->indent_top] && scan < lx->len && next_ch != '}') {
        return fail_lex(lx, (uint32_t)scan, "Inconsistent indentation");
    }
    lx->line_is_block_hdr = false;
    lx->last_was_colon = false;
    lx->line_had_tok = false;
    return true;
}

static bool lex_expr_tokens(LexerState *lx, bool stop_on_interp_brace) {
    int interp_brace_depth = 0;

    while (lx->pos < lx->len) {
        lx->pos = rush_simd_skip_ascii_ws(lx->src, lx->len, lx->pos);
        if (lx->pos >= lx->len) {
            break;
        }
        char c = lx->src[lx->pos];
        if (c == '\n' || c == '\r') {
            if (!handle_newline_and_indent(lx)) {
                return false;
            }
            continue;
        }
        if (c == '/' && lx->pos + 1 < lx->len) {
            if (lx->src[lx->pos + 1] == '/') {
                lx->pos = rush_simd_find_line_break(lx->src, lx->len, lx->pos + 2);
                continue;
            }
            if (lx->src[lx->pos + 1] == '*') {
                if (!skip_block_comment(lx)) {
                    return false;
                }
                continue;
            }
        }
        if (stop_on_interp_brace && c == '}' && interp_brace_depth == 0) {
            lx->pos++;
            return true;
        }

        uint32_t start = (uint32_t)lx->pos;
        if (c == '\'' || c == '"') {
            if (!lex_string(lx)) {
                return false;
            }
            lx->last_was_colon = false;
            lx->line_had_tok = true;
            continue;
        }
        if (isdigit((unsigned char)c)) {
            if (!lex_number(lx)) {
                return false;
            }
            lx->last_was_colon = false;
            lx->line_had_tok = true;
            continue;
        }
        if (is_ident_start_byte((unsigned char)c)) {
            if (c == '$') {
                if (lx->pos + 1 >= lx->len || !is_ident_cont_byte((unsigned char)lx->src[lx->pos + 1])) {
                    return fail_lex(lx, start, "Bare '$' is invalid");
                }
                lx->pos++;
            }
            lx->pos = rush_simd_skip_ident_continue(lx->src, lx->len, lx->pos);
            while (lx->pos < lx->len && (unsigned char)lx->src[lx->pos] >= 0x80) {
                lx->pos++;
                lx->pos = rush_simd_skip_ident_continue(lx->src, lx->len, lx->pos);
            }
            uint32_t end = (uint32_t)lx->pos;
            size_t tlen = (size_t)(end - start);
            RushTokKind kw = classify_keyword(lx->src + start, tlen);
            if (!lx->line_had_tok &&
                (kw == TOK_KW_FN || kw == TOK_KW_ASYNC || kw == TOK_KW_IF || kw == TOK_KW_ELSE ||
                 kw == TOK_KW_WHILE || kw == TOK_KW_FOR || kw == TOK_KW_REGION)) {
                lx->line_is_block_hdr = true;
            }
            const char *interned = rush_intern_n(lx->interner, lx->src + start, tlen);
            emit_tok(
                lx,
                (RushToken){
                    .kind = kw,
                    .start = start,
                    .end = end,
                    .text = interned,
                    .text_len = (uint32_t)tlen,
                }
            );
            lx->last_was_colon = false;
            lx->line_had_tok = true;
            continue;
        }

        lx->pos++;
        char n = (lx->pos < lx->len) ? lx->src[lx->pos] : '\0';
        RushTokKind kind = TOK_EOF;
        switch (c) {
            case '(': kind = TOK_LPAREN; lx->group_depth++; break;
            case ')': kind = TOK_RPAREN; if (lx->group_depth > 0) lx->group_depth--; break;
            case '[': kind = TOK_LBRACKET; lx->group_depth++; break;
            case ']': kind = TOK_RBRACKET; if (lx->group_depth > 0) lx->group_depth--; break;
            case '{':
                kind = TOK_LBRACE;
                lx->line_is_block_hdr = false;
                if (lx->brace_top < 128) lx->brace_col[lx->brace_top++] = -1;
                if (stop_on_interp_brace) interp_brace_depth++;
                break;
            case '}':
                kind = TOK_RBRACE;
                if (lx->brace_top > 0) lx->brace_top--;
                if (stop_on_interp_brace && interp_brace_depth > 0) interp_brace_depth--;
                break;
            case ',': kind = TOK_COMMA; break;
            case ';': kind = TOK_SEMI; break;
            case ':':
                kind = TOK_COLON;
                lx->last_was_colon = true;
                emit_simple(lx, kind, start, (uint32_t)lx->pos);
                lx->line_had_tok = true;
                continue;
            case '~': kind = TOK_TILDE; break;
            case '^': kind = TOK_CARET; break;
            case '?':
                if (n == '?') { kind = TOK_QQUESTION; lx->pos++; }
                else kind = TOK_QUESTION;
                break;
            case '.':
                if (n == '.') { kind = TOK_DOTDOT; lx->pos++; }
                else kind = TOK_DOT;
                break;
            case '+':
                if (n == '=') { kind = TOK_PLUS_EQ; lx->pos++; }
                else kind = TOK_PLUS;
                break;
            case '-':
                if (n == '>') { kind = TOK_ARROW; lx->pos++; }
                else if (n == '=') { kind = TOK_MINUS_EQ; lx->pos++; }
                else kind = TOK_MINUS;
                break;
            case '*':
                if (n == '*') { kind = TOK_STARSTAR; lx->pos++; }
                else if (n == '=') { kind = TOK_STAR_EQ; lx->pos++; }
                else kind = TOK_STAR;
                break;
            case '/':
                if (n == '=') { kind = TOK_SLASH_EQ; lx->pos++; }
                else kind = TOK_SLASH;
                break;
            case '%':
                if (n == '=') { kind = TOK_PERCENT_EQ; lx->pos++; }
                else kind = TOK_PERCENT;
                break;
            case '!':
                if (n == '=') { kind = TOK_NEQ; lx->pos++; }
                else kind = TOK_BANG;
                break;
            case '=':
                if (n == '=') { kind = TOK_EQEQ; lx->pos++; }
                else if (n == '>') { kind = TOK_FAT_ARROW; lx->pos++; }
                else kind = TOK_EQ;
                break;
            case '<':
                if (n == '=') { kind = TOK_LE; lx->pos++; }
                else if (n == '<') { kind = TOK_SHL; lx->pos++; }
                else kind = TOK_LT;
                break;
            case '>':
                if (n == '=') { kind = TOK_GE; lx->pos++; }
                else if (n == '>') { kind = TOK_SHR; lx->pos++; }
                else kind = TOK_GT;
                break;
            case '&':
                if (n == '&') { kind = TOK_AMPAMP; lx->pos++; }
                else kind = TOK_AMP;
                break;
            case '|':
                if (n == '|') { kind = TOK_PIPEPIPE; lx->pos++; }
                else kind = TOK_PIPE;
                break;
            default:
                return fail_lex(lx, start, "Unexpected character");
        }
        emit_simple(lx, kind, start, (uint32_t)lx->pos);
        lx->last_was_colon = false;
        lx->line_had_tok = true;
    }

    if (stop_on_interp_brace) {
        return fail_lex(lx, (uint32_t)lx->pos, "Unterminated string interpolation");
    }
    return true;
}

bool rush_lex(
    const char *src,
    size_t len,
    RushInterner *interner,
    RushTokenStream *out,
    char **out_error,
    uint32_t *out_err_pos
) {
    memset(out, 0, sizeof(*out));
    LexerState lx = {
        .src = src,
        .len = len,
        .pos = 0,
        .interner = interner,
        .out = out,
        .out_error = out_error,
        .out_err_pos = out_err_pos,
        .group_depth = 0,
        .indent_stack = {0},
        .indent_top = 0,
        .line_is_block_hdr = false,
        .last_was_colon = false,
        .line_had_tok = false,
    };
    /* Skip optional UTF-8 BOM or shebang line */
    if (len >= 3 && (uint8_t)src[0] == 0xEF && (uint8_t)src[1] == 0xBB && (uint8_t)src[2] == 0xBF) {
        lx.pos = 3;
    }
    if (lx.pos + 1 < len && src[lx.pos] == '#' && src[lx.pos + 1] == '!') {
        lx.pos = rush_simd_find_line_break(src, len, lx.pos);
    }

    if (!lex_expr_tokens(&lx, false)) {
        rush_tokens_free(out);
        return false;
    }
    while (lx.indent_top > 0) {
        lx.indent_top--;
        emit_simple(&lx, TOK_DEDENT, (uint32_t)len, (uint32_t)len);
    }
    emit_simple(&lx, TOK_EOF, (uint32_t)len, (uint32_t)len);
    return true;
}

void rush_tokens_free(RushTokenStream *ts) {
    free(ts->tokens);
    ts->tokens = NULL;
    ts->count = 0;
    ts->cap = 0;
}
