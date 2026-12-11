#ifndef RUSH_LEXER_H
#define RUSH_LEXER_H

#include "intern.h"

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

typedef enum RushTokKind {
    TOK_EOF = 0,
    TOK_NEWLINE,
    TOK_INDENT,
    TOK_DEDENT,

    TOK_IDENT,
    TOK_INT,
    TOK_FLOAT,
    TOK_STR,
    TOK_STR_PART,
    TOK_INTERP_START,
    TOK_INTERP_END,

    /* Keywords */
    TOK_KW_FN,
    TOK_KW_ASYNC,
    TOK_KW_AWAIT,
    TOK_KW_SPAWN,
    TOK_KW_LET,
    TOK_KW_CONST,
    TOK_KW_MUT,
    TOK_KW_IF,
    TOK_KW_ELSE,
    TOK_KW_WHILE,
    TOK_KW_FOR,
    TOK_KW_IN,
    TOK_KW_RETURN,
    TOK_KW_BREAK,
    TOK_KW_CONTINUE,
    TOK_KW_STRUCT,
    TOK_KW_ENUM,
    TOK_KW_TYPE,
    TOK_KW_MATCH,
    TOK_KW_WHEN,
    TOK_KW_REGION,
    TOK_KW_IMPORT,
    TOK_KW_TRUE,
    TOK_KW_FALSE,
    TOK_KW_NULL,
    TOK_KW_AND,
    TOK_KW_OR,
    TOK_KW_NOT,

    /* Punctuation & Operators */
    TOK_LPAREN,
    TOK_RPAREN,
    TOK_LBRACKET,
    TOK_RBRACKET,
    TOK_LBRACE,
    TOK_RBRACE,
    TOK_COMMA,
    TOK_COLON,
    TOK_SEMI,
    TOK_DOT,
    TOK_DOTDOT,
    TOK_QUESTION,
    TOK_QQUESTION,
    TOK_ARROW,
    TOK_FAT_ARROW,

    TOK_PLUS,
    TOK_MINUS,
    TOK_STAR,
    TOK_STARSTAR,
    TOK_SLASH,
    TOK_PERCENT,
    TOK_BANG,
    TOK_TILDE,
    TOK_AMP,
    TOK_AMPAMP,
    TOK_PIPE,
    TOK_PIPEPIPE,
    TOK_CARET,
    TOK_SHL,
    TOK_SHR,
    TOK_EQ,
    TOK_EQEQ,
    TOK_NEQ,
    TOK_LT,
    TOK_LE,
    TOK_GT,
    TOK_GE,
    TOK_PLUS_EQ,
    TOK_MINUS_EQ,
    TOK_STAR_EQ,
    TOK_SLASH_EQ,
    TOK_PERCENT_EQ,
} RushTokKind;

typedef struct RushToken {
    RushTokKind kind;
    uint32_t start;
    uint32_t end;
    const char *text; /* interned for ident/str/float/int, or decoded str */
    uint32_t text_len;
    int64_t int_val;
    double float_val;
} RushToken;

typedef struct RushTokenStream {
    RushToken *tokens;
    size_t count;
    size_t cap;
} RushTokenStream;

/* Public SIMD scan primitives exposed for differential unit testing */
size_t rush_simd_skip_ascii_ws(const char *src, size_t len, size_t pos);
size_t rush_simd_find_line_break(const char *src, size_t len, size_t pos);
size_t rush_simd_scan_plain_string(const char *src, size_t len, size_t pos, char quote);
size_t rush_simd_skip_ident_continue(const char *src, size_t len, size_t pos);

bool rush_lex(
    const char *src,
    size_t len,
    RushInterner *interner,
    RushTokenStream *out,
    char **out_error,
    uint32_t *out_err_pos
);

void rush_tokens_free(RushTokenStream *ts);

#endif /* RUSH_LEXER_H */
