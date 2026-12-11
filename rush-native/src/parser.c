#include "ast.h"

#include <ctype.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

typedef struct Parser {
    const RushToken *toks;
    size_t count;
    size_t pos;
    RushInterner *interner;
    RushAstChunkNode *arena;
    char **out_error;
    uint32_t *out_err_pos;
    bool had_error;
    int depth;
} Parser;

static void *ast_alloc(Parser *p, size_t bytes) {
    bytes = (bytes + 15u) & ~15u;
    if (!p->arena || p->arena->used + bytes > p->arena->cap) {
        size_t cap = bytes > 32768u ? bytes : 32768u;
        RushAstChunkNode *node = malloc(sizeof(RushAstChunkNode) + cap);
        node->next = p->arena;
        node->used = 0;
        node->cap = cap;
        p->arena = node;
    }
    void *ptr = p->arena->data + p->arena->used;
    p->arena->used += bytes;
    memset(ptr, 0, bytes);
    return ptr;
}

#define NEW_AST(p, T) ((T *)ast_alloc((p), sizeof(T)))
#define NEW_ARR(p, T, n) ((n) ? (T *)ast_alloc((p), sizeof(T) * (n)) : NULL)

static const RushToken *peek(const Parser *p, size_t offset) {
    size_t idx = p->pos + offset;
    if (idx >= p->count) {
        return &p->toks[p->count - 1];
    }
    return &p->toks[idx];
}

static const RushToken *cur(const Parser *p) {
    return peek(p, 0);
}

static const RushToken *advance(Parser *p) {
    const RushToken *t = cur(p);
    if (p->pos + 1 < p->count) {
        p->pos++;
    }
    return t;
}

static bool match(Parser *p, RushTokKind k) {
    if (cur(p)->kind == k) {
        advance(p);
        return true;
    }
    return false;
}

static void skip_seps(Parser *p) {
    while (cur(p)->kind == TOK_NEWLINE || cur(p)->kind == TOK_SEMI) {
        advance(p);
    }
}

static bool fail_parse(Parser *p, const RushToken *t, const char *msg) {
    if (!p->had_error) {
        p->had_error = true;
        if (p->out_error && !*p->out_error) {
            *p->out_error = strdup(msg);
        }
        if (p->out_err_pos) {
            *p->out_err_pos = t ? t->start : 0;
        }
    }
    return false;
}

static bool expect(Parser *p, RushTokKind k, const char *msg) {
    if (cur(p)->kind == k) {
        advance(p);
        return true;
    }
    return fail_parse(p, cur(p), msg);
}

static RushAstExpr *parse_expr(Parser *p);
static RushAstStmt *parse_stmt(Parser *p);
static RushAstPat *parse_pat(Parser *p);
static RushAstType *parse_type(Parser *p);

static RushAstStmt **parse_body_stmts(Parser *p, size_t *out_count) {
    size_t cap = 8, n = 0;
    RushAstStmt **arr = malloc(cap * sizeof(RushAstStmt *));
    bool is_brace = false;
    bool is_indent = false;

    if (match(p, TOK_LBRACE)) {
        is_brace = true;
    } else if (match(p, TOK_COLON)) {
        skip_seps(p);
        if (match(p, TOK_LBRACE)) {
            is_brace = true;
        } else if (match(p, TOK_INDENT)) {
            is_indent = true;
        } else {
            /* Single-line body after colon: fn f(x): return x */
            RushAstStmt *s = parse_stmt(p);
            if (s) {
                arr[n++] = s;
            }
            goto done;
        }
    } else {
        skip_seps(p);
        if (match(p, TOK_INDENT)) {
            is_indent = true;
        } else {
            free(arr);
            fail_parse(p, cur(p), "Expected block '{' or indented body");
            *out_count = 0;
            return NULL;
        }
    }

    for (;;) {
        skip_seps(p);
        if (p->had_error || cur(p)->kind == TOK_EOF) {
            if (is_brace) {
                fail_parse(p, cur(p), "Unclosed '{' block");
            }
            break;
        }
        if (is_brace && match(p, TOK_RBRACE)) {
            break;
        }
        if (is_indent && match(p, TOK_DEDENT)) {
            break;
        }
        RushAstStmt *s = parse_stmt(p);
        if (!s) {
            break;
        }
        if (n == cap) {
            cap *= 2;
            arr = realloc(arr, cap * sizeof(RushAstStmt *));
        }
        arr[n++] = s;
    }

done:;
    RushAstStmt **res = NEW_ARR(p, RushAstStmt *, n);
    if (n > 0) {
        memcpy(res, arr, n * sizeof(RushAstStmt *));
    }
    free(arr);
    *out_count = n;
    return res;
}

static RushAstType *parse_type(Parser *p) {
    if (cur(p)->kind != TOK_IDENT) {
        fail_parse(p, cur(p), "Expected type name");
        return NULL;
    }
    RushAstType *ty = NEW_AST(p, RushAstType);
    ty->name = advance(p)->text;
    if (match(p, TOK_LBRACKET)) {
        size_t cap = 4, n = 0;
        RushAstType **args = malloc(cap * sizeof(RushAstType *));
        if (cur(p)->kind != TOK_RBRACKET) {
            for (;;) {
                RushAstType *a = parse_type(p);
                if (!a) break;
                if (n == cap) {
                    cap *= 2;
                    args = realloc(args, cap * sizeof(RushAstType *));
                }
                args[n++] = a;
                if (!match(p, TOK_COMMA)) break;
            }
        }
        expect(p, TOK_RBRACKET, "Expected ']' in type arguments");
        ty->args = NEW_ARR(p, RushAstType *, n);
        if (n > 0) memcpy(ty->args, args, n * sizeof(RushAstType *));
        ty->arg_count = n;
        free(args);
    }
    return ty;
}

static RushAstPat *parse_pat(Parser *p) {
    const RushToken *t = cur(p);
    RushAstPat *pat = NEW_AST(p, RushAstPat);
    pat->start = t->start;

    if (t->kind == TOK_IDENT && strcmp(t->text, "_") == 0) {
        advance(p);
        pat->kind = PAT_WILDCARD;
        pat->end = t->end;
        return pat;
    }
    if (t->kind == TOK_KW_TRUE || t->kind == TOK_KW_FALSE) {
        advance(p);
        pat->kind = PAT_BOOL;
        pat->bool_val = (t->kind == TOK_KW_TRUE);
        pat->end = t->end;
        return pat;
    }
    if (t->kind == TOK_KW_NULL) {
        advance(p);
        pat->kind = PAT_NULL;
        pat->end = t->end;
        return pat;
    }
    if (t->kind == TOK_INT) {
        advance(p);
        pat->kind = PAT_INT;
        pat->int_val = t->int_val;
        pat->end = t->end;
        return pat;
    }
    if (t->kind == TOK_FLOAT) {
        advance(p);
        pat->kind = PAT_FLOAT;
        pat->float_val = t->float_val;
        pat->end = t->end;
        return pat;
    }
    if (t->kind == TOK_MINUS && (peek(p, 1)->kind == TOK_INT || peek(p, 1)->kind == TOK_FLOAT)) {
        advance(p);
        const RushToken *num = advance(p);
        if (num->kind == TOK_INT) {
            pat->kind = PAT_INT;
            pat->int_val = -num->int_val;
        } else {
            pat->kind = PAT_FLOAT;
            pat->float_val = -num->float_val;
        }
        pat->end = num->end;
        return pat;
    }
    if (t->kind == TOK_STR) {
        advance(p);
        pat->kind = PAT_STR;
        pat->name = t->text;
        pat->str_len = t->text_len;
        pat->end = t->end;
        return pat;
    }
    if (match(p, TOK_LPAREN)) {
        size_t cap = 4, n = 0;
        RushAstPat **items = malloc(cap * sizeof(RushAstPat *));
        if (cur(p)->kind != TOK_RPAREN) {
            for (;;) {
                RushAstPat *sub = parse_pat(p);
                if (!sub) break;
                if (n == cap) {
                    cap *= 2;
                    items = realloc(items, cap * sizeof(RushAstPat *));
                }
                items[n++] = sub;
                if (!match(p, TOK_COMMA)) break;
                if (cur(p)->kind == TOK_RPAREN) break;
            }
        }
        expect(p, TOK_RPAREN, "Expected ')' in tuple pattern");
        pat->kind = PAT_TUPLE;
        pat->items = NEW_ARR(p, RushAstPat *, n);
        if (n > 0) memcpy(pat->items, items, n * sizeof(RushAstPat *));
        pat->item_count = n;
        pat->end = peek(p, -1)->end;
        free(items);
        return pat;
    }
    if (match(p, TOK_LBRACE)) {
        size_t cap = 4, n = 0;
        RushPatField *fields = malloc(cap * sizeof(RushPatField));
        if (cur(p)->kind != TOK_RBRACE) {
            for (;;) {
                if (cur(p)->kind != TOK_IDENT) {
                    fail_parse(p, cur(p), "Expected field name in record pattern");
                    break;
                }
                const char *key = advance(p)->text;
                RushAstPat *sub = NULL;
                if (match(p, TOK_COLON)) {
                    sub = parse_pat(p);
                } else {
                    sub = NEW_AST(p, RushAstPat);
                    sub->kind = PAT_BIND;
                    sub->name = key;
                    sub->start = t->start;
                    sub->end = t->end;
                }
                if (n == cap) {
                    cap *= 2;
                    fields = realloc(fields, cap * sizeof(RushPatField));
                }
                fields[n++] = (RushPatField){.key = key, .pat = sub};
                if (!match(p, TOK_COMMA)) break;
                if (cur(p)->kind == TOK_RBRACE) break;
            }
        }
        expect(p, TOK_RBRACE, "Expected '}' in record pattern");
        pat->kind = PAT_RECORD;
        pat->fields = NEW_ARR(p, RushPatField, n);
        if (n > 0) memcpy(pat->fields, fields, n * sizeof(RushPatField));
        pat->field_count = n;
        pat->end = peek(p, -1)->end;
        free(fields);
        return pat;
    }
    if (t->kind == TOK_IDENT) {
        advance(p);
        const char *name = t->text;
        if (match(p, TOK_DOT)) {
            if (cur(p)->kind != TOK_IDENT) {
                fail_parse(p, cur(p), "Expected variant name after '.'");
                return NULL;
            }
            name = advance(p)->text;
        }
        if (match(p, TOK_LPAREN)) {
            size_t cap = 4, n = 0;
            RushAstPat **items = malloc(cap * sizeof(RushAstPat *));
            if (cur(p)->kind != TOK_RPAREN) {
                for (;;) {
                    RushAstPat *sub = parse_pat(p);
                    if (!sub) break;
                    if (n == cap) {
                        cap *= 2;
                        items = realloc(items, cap * sizeof(RushAstPat *));
                    }
                    items[n++] = sub;
                    if (!match(p, TOK_COMMA)) break;
                    if (cur(p)->kind == TOK_RPAREN) break;
                }
            }
            expect(p, TOK_RPAREN, "Expected ')' in variant pattern");
            pat->kind = PAT_VARIANT;
            pat->name = name;
            pat->items = NEW_ARR(p, RushAstPat *, n);
            if (n > 0) memcpy(pat->items, items, n * sizeof(RushAstPat *));
            pat->item_count = n;
            pat->end = peek(p, -1)->end;
            free(items);
            return pat;
        }
        pat->kind = PAT_BIND;
        pat->name = name;
        pat->end = t->end;
        return pat;
    }

    fail_parse(p, t, "Invalid pattern");
    return NULL;
}

static bool is_lambda_paren(const Parser *p) {
    /* Lookahead from '(' to matching ')' followed by '=>' */
    if (cur(p)->kind != TOK_LPAREN) {
        return false;
    }
    int depth = 0;
    size_t i = 0;
    while (p->pos + i < p->count) {
        RushTokKind k = peek(p, i)->kind;
        if (k == TOK_LPAREN) depth++;
        else if (k == TOK_RPAREN) {
            depth--;
            if (depth == 0) {
                return peek(p, i + 1)->kind == TOK_FAT_ARROW;
            }
        } else if (k == TOK_EOF) {
            return false;
        }
        i++;
    }
    return false;
}

static RushAstExpr *parse_lambda_from_paren(Parser *p) {
    uint32_t start = cur(p)->start;
    expect(p, TOK_LPAREN, "Expected '('");
    size_t cap = 4, n = 0;
    RushFnParam *params = malloc(cap * sizeof(RushFnParam));
    if (cur(p)->kind != TOK_RPAREN) {
        for (;;) {
            RushAstPat *pat = parse_pat(p);
            if (!pat) break;
            RushAstType *ann = NULL;
            if (match(p, TOK_COLON)) {
                ann = parse_type(p);
            }
            if (n == cap) {
                cap *= 2;
                params = realloc(params, cap * sizeof(RushFnParam));
            }
            params[n++] = (RushFnParam){
                .pat = pat,
                .name = (pat->kind == PAT_BIND) ? pat->name : NULL,
                .type_ann = ann,
            };
            if (!match(p, TOK_COMMA)) break;
        }
    }
    expect(p, TOK_RPAREN, "Expected ')'");
    expect(p, TOK_FAT_ARROW, "Expected '=>'");

    RushAstExpr *e = NEW_AST(p, RushAstExpr);
    e->kind = EXPR_LAMBDA;
    e->start = start;
    e->u.lambda.params = NEW_ARR(p, RushFnParam, n);
    if (n > 0) memcpy(e->u.lambda.params, params, n * sizeof(RushFnParam));
    e->u.lambda.param_count = n;
    free(params);

    if (cur(p)->kind == TOK_LBRACE) {
        e->u.lambda.body_stmts = parse_body_stmts(p, &e->u.lambda.body_stmt_count);
        e->end = peek(p, -1)->end;
    } else {
        e->u.lambda.body_expr = parse_expr(p);
        e->end = e->u.lambda.body_expr ? e->u.lambda.body_expr->end : cur(p)->end;
    }
    return e;
}

static bool lookahead_is_record_lit(const Parser *p) {
    /* cur(p) is TOK_LBRACE */
    size_t i = 1;
    while (peek(p, i)->kind == TOK_NEWLINE) {
        i++;
    }
    RushTokKind k1 = peek(p, i)->kind;
    if (k1 == TOK_RBRACE || k1 == TOK_DOTDOT) {
        return true;
    }
    if (k1 == TOK_IDENT) {
        RushTokKind k2 = peek(p, i + 1)->kind;
        if (k2 == TOK_COLON || k2 == TOK_COMMA || (i == 1 && k2 == TOK_RBRACE)) {
            return true;
        }
        if (k2 == TOK_NEWLINE) {
            size_t j = i + 2;
            while (peek(p, j)->kind == TOK_NEWLINE) {
                j++;
            }
            RushTokKind kj = peek(p, j)->kind;
            if (kj == TOK_COLON || kj == TOK_COMMA) {
                return true;
            }
        }
    }
    if (k1 == TOK_STR) {
        size_t j = i + 1;
        while (peek(p, j)->kind == TOK_NEWLINE) {
            j++;
        }
        if (peek(p, j)->kind == TOK_COLON) {
            return true;
        }
    }
    return false;
}

static RushAstExpr *parse_record_fields(Parser *p, const char *struct_name, uint32_t start) {
    expect(p, TOK_LBRACE, "Expected '{'");
    size_t cap = 4, n = 0;
    RushRecordField *fields = malloc(cap * sizeof(RushRecordField));
    skip_seps(p);
    while (cur(p)->kind != TOK_RBRACE && cur(p)->kind != TOK_EOF && !p->had_error) {
        RushRecordField f = {0};
        if (match(p, TOK_DOTDOT)) {
            f.is_spread = true;
            f.value = parse_expr(p);
        } else if (cur(p)->kind == TOK_IDENT || cur(p)->kind == TOK_STR) {
            const char *key = advance(p)->text;
            f.key = key;
            if (match(p, TOK_COLON)) {
                f.value = parse_expr(p);
            } else {
                /* Shorthand { x } -> { x: x } */
                RushAstExpr *val = NEW_AST(p, RushAstExpr);
                val->kind = EXPR_IDENT;
                val->start = peek(p, -1)->start;
                val->end = peek(p, -1)->end;
                val->u.str.data = key;
                val->u.str.len = (uint32_t)strlen(key);
                f.value = val;
            }
        } else {
            fail_parse(p, cur(p), "Expected record field or '}'");
            break;
        }
        if (n == cap) {
            cap *= 2;
            fields = realloc(fields, cap * sizeof(RushRecordField));
        }
        fields[n++] = f;
        skip_seps(p);
        if (match(p, TOK_COMMA)) {
            skip_seps(p);
        } else {
            break;
        }
    }
    expect(p, TOK_RBRACE, "Expected '}'");
    RushAstExpr *e = NEW_AST(p, RushAstExpr);
    e->kind = struct_name ? EXPR_STRUCT_LIT : EXPR_RECORD;
    e->start = start;
    e->end = peek(p, -1)->end;
    e->u.rec.struct_name = struct_name;
    e->u.rec.fields = NEW_ARR(p, RushRecordField, n);
    if (n > 0) memcpy(e->u.rec.fields, fields, n * sizeof(RushRecordField));
    e->u.rec.count = n;
    free(fields);
    return e;
}

static RushAstExpr *parse_if_expr(Parser *p, uint32_t start) {
    if (match(p, TOK_KW_LET)) {
        RushAstExpr *e = NEW_AST(p, RushAstExpr);
        e->kind = EXPR_IF_LET;
        e->start = start;
        e->u.if_expr.pat = parse_pat(p);
        expect(p, TOK_EQ, "Expected '=' in if let");
        e->u.if_expr.cond = parse_expr(p);
        e->u.if_expr.then_stmts = parse_body_stmts(p, &e->u.if_expr.then_count);
        skip_seps(p);
        if (match(p, TOK_KW_ELSE)) {
            if (cur(p)->kind == TOK_KW_IF) {
                uint32_t estart = advance(p)->start;
                RushAstStmt *s = NEW_AST(p, RushAstStmt);
                s->kind = STMT_EXPR;
                s->start = estart;
                s->u.expr = parse_if_expr(p, estart);
                s->end = s->u.expr ? s->u.expr->end : estart;
                e->u.if_expr.else_stmts = NEW_ARR(p, RushAstStmt *, 1);
                e->u.if_expr.else_stmts[0] = s;
                e->u.if_expr.else_count = 1;
            } else {
                e->u.if_expr.else_stmts = parse_body_stmts(p, &e->u.if_expr.else_count);
            }
        }
        e->end = peek(p, -1)->end;
        return e;
    }

    RushAstExpr *e = NEW_AST(p, RushAstExpr);
    e->kind = EXPR_IF;
    e->start = start;
    e->u.if_expr.cond = parse_expr(p);
    e->u.if_expr.then_stmts = parse_body_stmts(p, &e->u.if_expr.then_count);
    skip_seps(p);
    if (match(p, TOK_KW_ELSE)) {
        if (cur(p)->kind == TOK_KW_IF) {
            uint32_t estart = advance(p)->start;
            RushAstStmt *s = NEW_AST(p, RushAstStmt);
            s->kind = STMT_EXPR;
            s->start = estart;
            s->u.expr = parse_if_expr(p, estart);
            s->end = s->u.expr ? s->u.expr->end : estart;
            e->u.if_expr.else_stmts = NEW_ARR(p, RushAstStmt *, 1);
            e->u.if_expr.else_stmts[0] = s;
            e->u.if_expr.else_count = 1;
        } else {
            e->u.if_expr.else_stmts = parse_body_stmts(p, &e->u.if_expr.else_count);
        }
    }
    e->end = peek(p, -1)->end;
    return e;
}

static RushAstExpr *parse_primary(Parser *p) {
    if (++p->depth > 512) {
        p->depth--;
        fail_parse(p, cur(p), "Expression nesting exceeds parser cap");
        return NULL;
    }

    const RushToken *t = cur(p);
    RushAstExpr *res = NULL;

    if (t->kind == TOK_KW_NULL) {
        advance(p);
        res = NEW_AST(p, RushAstExpr);
        res->kind = EXPR_NULL;
        res->start = t->start;
        res->end = t->end;
    } else if (t->kind == TOK_KW_TRUE || t->kind == TOK_KW_FALSE) {
        advance(p);
        res = NEW_AST(p, RushAstExpr);
        res->kind = EXPR_BOOL;
        res->start = t->start;
        res->end = t->end;
        res->u.bool_val = (t->kind == TOK_KW_TRUE);
    } else if (t->kind == TOK_INT) {
        advance(p);
        res = NEW_AST(p, RushAstExpr);
        res->kind = EXPR_INT;
        res->start = t->start;
        res->end = t->end;
        res->u.int_val = t->int_val;
    } else if (t->kind == TOK_FLOAT) {
        advance(p);
        res = NEW_AST(p, RushAstExpr);
        res->kind = EXPR_FLOAT;
        res->start = t->start;
        res->end = t->end;
        res->u.num.float_val = t->float_val;
        res->u.num.exact_int = t->int_val;
        res->u.num.is_int_like = (t->text_len == 1);
    } else if (t->kind == TOK_STR) {
        advance(p);
        res = NEW_AST(p, RushAstExpr);
        res->kind = EXPR_STR;
        res->start = t->start;
        res->end = t->end;
        res->u.str.data = t->text;
        res->u.str.len = t->text_len;
    } else if (t->kind == TOK_STR_PART) {
        size_t cap = 8, n = 0;
        RushAstExpr **parts = malloc(cap * sizeof(RushAstExpr *));
        uint32_t start = t->start;
        for (;;) {
            if (cur(p)->kind != TOK_STR_PART) {
                break;
            }
            const RushToken *pt = advance(p);
            RushAstExpr *lit = NEW_AST(p, RushAstExpr);
            lit->kind = EXPR_STR;
            lit->start = pt->start;
            lit->end = pt->end;
            lit->u.str.data = pt->text;
            lit->u.str.len = pt->text_len;
            if (n == cap) {
                cap *= 2;
                parts = realloc(parts, cap * sizeof(RushAstExpr *));
            }
            parts[n++] = lit;
            if (!match(p, TOK_INTERP_START)) {
                break;
            }
            RushAstExpr *sub = parse_expr(p);
            expect(p, TOK_INTERP_END, "Expected '}' in string interpolation");
            if (n == cap) {
                cap *= 2;
                parts = realloc(parts, cap * sizeof(RushAstExpr *));
            }
            parts[n++] = sub;
        }
        res = NEW_AST(p, RushAstExpr);
        res->kind = EXPR_INTERP;
        res->start = start;
        res->end = peek(p, -1)->end;
        res->u.list.parts = NEW_ARR(p, RushAstExpr *, n);
        if (n > 0) memcpy(res->u.list.parts, parts, n * sizeof(RushAstExpr *));
        res->u.list.count = n;
        free(parts);
    } else if (match(p, TOK_KW_ASYNC)) {
        if (cur(p)->kind == TOK_LPAREN && is_lambda_paren(p)) {
            res = parse_lambda_from_paren(p);
            res->start = t->start;
            res->u.lambda.is_async = true;
        } else if (match(p, TOK_FAT_ARROW)) {
            res = NEW_AST(p, RushAstExpr);
            res->kind = EXPR_LAMBDA;
            res->start = t->start;
            res->u.lambda.is_async = true;
            if (cur(p)->kind == TOK_LBRACE) {
                res->u.lambda.body_stmts = parse_body_stmts(p, &res->u.lambda.body_stmt_count);
                res->end = peek(p, -1)->end;
            } else {
                res->u.lambda.body_expr = parse_expr(p);
                res->end = res->u.lambda.body_expr ? res->u.lambda.body_expr->end : cur(p)->end;
            }
        } else if (cur(p)->kind == TOK_IDENT && peek(p, 1)->kind == TOK_FAT_ARROW) {
            const RushToken *id = advance(p);
            advance(p);
            RushAstPat *pat = NEW_AST(p, RushAstPat);
            pat->kind = PAT_BIND;
            pat->name = id->text;
            pat->start = id->start;
            pat->end = id->end;
            res = NEW_AST(p, RushAstExpr);
            res->kind = EXPR_LAMBDA;
            res->start = t->start;
            res->u.lambda.is_async = true;
            res->u.lambda.params = NEW_ARR(p, RushFnParam, 1);
            res->u.lambda.params[0] = (RushFnParam){.pat = pat, .name = id->text, .type_ann = NULL};
            res->u.lambda.param_count = 1;
            if (cur(p)->kind == TOK_LBRACE) {
                res->u.lambda.body_stmts = parse_body_stmts(p, &res->u.lambda.body_stmt_count);
                res->end = peek(p, -1)->end;
            } else {
                res->u.lambda.body_expr = parse_expr(p);
                res->end = res->u.lambda.body_expr ? res->u.lambda.body_expr->end : cur(p)->end;
            }
        } else {
            fail_parse(p, cur(p), "Expected '=>' or '(params) =>' after 'async'");
            return NULL;
        }
    } else if (t->kind == TOK_IDENT && strcmp(t->text, "_") == 0) {
        advance(p);
        res = NEW_AST(p, RushAstExpr);
        res->kind = EXPR_PLACEHOLDER;
        res->start = t->start;
        res->end = t->end;
    } else if (t->kind == TOK_IDENT && peek(p, 1)->kind == TOK_FAT_ARROW) {
        advance(p);
        advance(p);
        RushAstPat *pat = NEW_AST(p, RushAstPat);
        pat->kind = PAT_BIND;
        pat->name = t->text;
        pat->start = t->start;
        pat->end = t->end;
        res = NEW_AST(p, RushAstExpr);
        res->kind = EXPR_LAMBDA;
        res->start = t->start;
        res->u.lambda.params = NEW_ARR(p, RushFnParam, 1);
        res->u.lambda.params[0] = (RushFnParam){.pat = pat, .name = t->text, .type_ann = NULL};
        res->u.lambda.param_count = 1;
        if (cur(p)->kind == TOK_LBRACE) {
            res->u.lambda.body_stmts = parse_body_stmts(p, &res->u.lambda.body_stmt_count);
            res->end = peek(p, -1)->end;
        } else {
            res->u.lambda.body_expr = parse_expr(p);
            res->end = res->u.lambda.body_expr ? res->u.lambda.body_expr->end : cur(p)->end;
        }
    } else if (t->kind == TOK_IDENT && peek(p, 1)->kind == TOK_LBRACE &&
               isupper((unsigned char)t->text[0])) {
        advance(p);
        res = parse_record_fields(p, t->text, t->start);
    } else if (t->kind == TOK_IDENT) {
        advance(p);
        res = NEW_AST(p, RushAstExpr);
        res->kind = EXPR_IDENT;
        res->start = t->start;
        res->end = t->end;
        res->u.str.data = t->text;
        res->u.str.len = t->text_len;
    } else if (t->kind == TOK_LPAREN) {
        if (is_lambda_paren(p)) {
            res = parse_lambda_from_paren(p);
        } else {
            uint32_t start = advance(p)->start;
            if (match(p, TOK_RPAREN)) {
                res = NEW_AST(p, RushAstExpr);
                res->kind = EXPR_TUPLE;
                res->start = start;
                res->end = peek(p, -1)->end;
            } else {
                RushAstExpr *first = parse_expr(p);
                if (match(p, TOK_COMMA)) {
                    size_t cap = 4, n = 0;
                    RushAstExpr **items = malloc(cap * sizeof(RushAstExpr *));
                    items[n++] = first;
                    while (cur(p)->kind != TOK_RPAREN && cur(p)->kind != TOK_EOF && !p->had_error) {
                        RushAstExpr *it = parse_expr(p);
                        if (n == cap) {
                            cap *= 2;
                            items = realloc(items, cap * sizeof(RushAstExpr *));
                        }
                        items[n++] = it;
                        if (!match(p, TOK_COMMA)) break;
                    }
                    expect(p, TOK_RPAREN, "Expected ')'");
                    res = NEW_AST(p, RushAstExpr);
                    res->kind = EXPR_TUPLE;
                    res->start = start;
                    res->end = peek(p, -1)->end;
                    res->u.list.parts = NEW_ARR(p, RushAstExpr *, n);
                    memcpy(res->u.list.parts, items, n * sizeof(RushAstExpr *));
                    res->u.list.count = n;
                    free(items);
                } else {
                    expect(p, TOK_RPAREN, "Expected ')'");
                    res = first;
                }
            }
        }
    } else if (t->kind == TOK_LBRACKET) {
        uint32_t start = advance(p)->start;
        size_t cap = 8, n = 0;
        RushAstExpr **items = malloc(cap * sizeof(RushAstExpr *));
        while (cur(p)->kind != TOK_RBRACKET && cur(p)->kind != TOK_EOF && !p->had_error) {
            RushAstExpr *it = parse_expr(p);
            if (n == cap) {
                cap *= 2;
                items = realloc(items, cap * sizeof(RushAstExpr *));
            }
            items[n++] = it;
            if (!match(p, TOK_COMMA)) break;
        }
        expect(p, TOK_RBRACKET, "Expected ']'");
        res = NEW_AST(p, RushAstExpr);
        res->kind = EXPR_LIST;
        res->start = start;
        res->end = peek(p, -1)->end;
        res->u.list.parts = NEW_ARR(p, RushAstExpr *, n);
        if (n > 0) memcpy(res->u.list.parts, items, n * sizeof(RushAstExpr *));
        res->u.list.count = n;
        free(items);
    } else if (t->kind == TOK_LBRACE) {
        if (lookahead_is_record_lit(p)) {
            res = parse_record_fields(p, NULL, t->start);
        } else {
            res = NEW_AST(p, RushAstExpr);
            res->kind = EXPR_BLOCK;
            res->start = t->start;
            res->u.block.stmts = parse_body_stmts(p, &res->u.block.count);
            res->end = peek(p, -1)->end;
        }
    } else if (match(p, TOK_KW_IF)) {
        res = parse_if_expr(p, t->start);
    } else if (match(p, TOK_KW_MATCH)) {
        RushAstExpr *scrut = parse_expr(p);
        expect(p, TOK_LBRACE, "Expected '{' in match");
        skip_seps(p);
        size_t cap = 8, n = 0;
        RushMatchArm *arms = malloc(cap * sizeof(RushMatchArm));
        while (cur(p)->kind != TOK_RBRACE && cur(p)->kind != TOK_EOF && !p->had_error) {
            RushAstPat *pat = parse_pat(p);
            RushAstExpr *guard = NULL;
            if (match(p, TOK_KW_WHEN) || match(p, TOK_KW_IF)) {
                guard = parse_expr(p);
            }
            expect(p, TOK_FAT_ARROW, "Expected '=>' in match arm");
            RushAstExpr *val = parse_expr(p);
            if (n == cap) {
                cap *= 2;
                arms = realloc(arms, cap * sizeof(RushMatchArm));
            }
            arms[n++] = (RushMatchArm){.pat = pat, .guard = guard, .value = val};
            if (match(p, TOK_COMMA)) {
                skip_seps(p);
            } else if (cur(p)->kind == TOK_NEWLINE || cur(p)->kind == TOK_SEMI) {
                skip_seps(p);
            } else {
                break;
            }
        }
        expect(p, TOK_RBRACE, "Expected '}' closing match");
        if (n == 0) {
            fail_parse(p, t, "Empty match expression");
        }
        res = NEW_AST(p, RushAstExpr);
        res->kind = EXPR_MATCH;
        res->start = t->start;
        res->end = peek(p, -1)->end;
        res->u.match_expr.scrutinee = scrut;
        res->u.match_expr.arms = NEW_ARR(p, RushMatchArm, n);
        if (n > 0) memcpy(res->u.match_expr.arms, arms, n * sizeof(RushMatchArm));
        res->u.match_expr.arm_count = n;
        free(arms);
    } else if (match(p, TOK_KW_BREAK) || match(p, TOK_KW_CONTINUE) || match(p, TOK_KW_RETURN)) {
        RushAstStmt *s = NEW_AST(p, RushAstStmt);
        s->start = t->start;
        if (t->kind == TOK_KW_BREAK) {
            s->kind = STMT_BREAK;
            s->end = t->end;
        } else if (t->kind == TOK_KW_CONTINUE) {
            s->kind = STMT_CONTINUE;
            s->end = t->end;
        } else {
            s->kind = STMT_RETURN;
            RushTokKind nk = cur(p)->kind;
            if (nk != TOK_NEWLINE && nk != TOK_SEMI && nk != TOK_COMMA && nk != TOK_RBRACE &&
                nk != TOK_DEDENT && nk != TOK_EOF) {
                s->u.expr = parse_expr(p);
                s->end = s->u.expr ? s->u.expr->end : t->end;
            } else {
                s->end = t->end;
            }
        }
        res = NEW_AST(p, RushAstExpr);
        res->kind = EXPR_BLOCK;
        res->start = t->start;
        res->end = s->end;
        res->u.block.stmts = NEW_ARR(p, RushAstStmt *, 1);
        res->u.block.stmts[0] = s;
        res->u.block.count = 1;
    } else {
        fail_parse(p, t, "Expected expression");
    }

    p->depth--;
    return res;
}

static RushAstExpr *parse_postfix(Parser *p) {
    RushAstExpr *e = parse_primary(p);
    while (e && !p->had_error) {
        if (match(p, TOK_LPAREN)) {
            size_t cap = 4, n = 0;
            RushAstExpr **args = malloc(cap * sizeof(RushAstExpr *));
            if (cur(p)->kind != TOK_RPAREN) {
                for (;;) {
                    RushAstExpr *a = parse_expr(p);
                    if (!a) break;
                    if (n == cap) {
                        cap *= 2;
                        args = realloc(args, cap * sizeof(RushAstExpr *));
                    }
                    args[n++] = a;
                    if (!match(p, TOK_COMMA)) break;
                    if (cur(p)->kind == TOK_RPAREN) break;
                }
            }
            expect(p, TOK_RPAREN, "Expected ')' after arguments");
            RushAstExpr *call = NEW_AST(p, RushAstExpr);
            call->kind = EXPR_CALL;
            call->start = e->start;
            call->end = peek(p, -1)->end;
            call->u.call.callee = e;
            call->u.call.args = NEW_ARR(p, RushAstExpr *, n);
            if (n > 0) memcpy(call->u.call.args, args, n * sizeof(RushAstExpr *));
            call->u.call.argc = n;
            free(args);
            e = call;
        } else if (match(p, TOK_DOT)) {
            if (cur(p)->kind != TOK_IDENT) {
                fail_parse(p, cur(p), "Expected member name after '.'");
                break;
            }
            const RushToken *mem = advance(p);
            RushAstExpr *m = NEW_AST(p, RushAstExpr);
            m->kind = EXPR_MEMBER;
            m->start = e->start;
            m->end = mem->end;
            m->u.member.obj = e;
            m->u.member.name = mem->text;
            e = m;
        } else if (match(p, TOK_LBRACKET)) {
            RushAstExpr *idx = parse_expr(p);
            expect(p, TOK_RBRACKET, "Expected ']'");
            RushAstExpr *ix = NEW_AST(p, RushAstExpr);
            ix->kind = EXPR_INDEX;
            ix->start = e->start;
            ix->end = peek(p, -1)->end;
            ix->u.index.obj = e;
            ix->u.index.index = idx;
            e = ix;
        } else {
            break;
        }
    }
    return e;
}

static RushAstExpr *parse_pow(Parser *p) {
    RushAstExpr *left = parse_postfix(p);
    if (left && match(p, TOK_STARSTAR)) {
        RushAstExpr *right = parse_pow(p);
        RushAstExpr *e = NEW_AST(p, RushAstExpr);
        e->kind = EXPR_BINARY;
        e->start = left->start;
        e->end = right ? right->end : left->end;
        e->u.binary.op = BIN_POW;
        e->u.binary.left = left;
        e->u.binary.right = right;
        return e;
    }
    return left;
}

static RushAstExpr *parse_unary(Parser *p) {
    const RushToken *t = cur(p);
    if (match(p, TOK_KW_AWAIT) || match(p, TOK_KW_SPAWN)) {
        bool is_await = (t->kind == TOK_KW_AWAIT);
        RushAstExpr *op = parse_unary(p);
        RushAstExpr *e = NEW_AST(p, RushAstExpr);
        e->kind = is_await ? EXPR_AWAIT : EXPR_SPAWN;
        e->start = t->start;
        e->end = op ? op->end : t->end;
        e->u.unary.operand = op;
        return e;
    }
    RushUnaryOp uop;
    if (match(p, TOK_MINUS)) uop = UNARY_NEG;
    else if (match(p, TOK_PLUS)) uop = UNARY_POS;
    else if (match(p, TOK_BANG) || match(p, TOK_KW_NOT)) uop = UNARY_NOT;
    else if (match(p, TOK_TILDE)) uop = UNARY_BIT_NOT;
    else return parse_pow(p);

    RushAstExpr *op = parse_unary(p);
    RushAstExpr *e = NEW_AST(p, RushAstExpr);
    e->kind = EXPR_UNARY;
    e->start = t->start;
    e->end = op ? op->end : t->end;
    e->u.unary.op = uop;
    e->u.unary.operand = op;
    return e;
}

static RushAstExpr *make_bin(Parser *p, RushBinOp op, RushAstExpr *l, RushAstExpr *r) {
    RushAstExpr *e = NEW_AST(p, RushAstExpr);
    e->kind = EXPR_BINARY;
    e->start = l->start;
    e->end = r ? r->end : l->end;
    e->u.binary.op = op;
    e->u.binary.left = l;
    e->u.binary.right = r;
    return e;
}

static RushAstExpr *parse_mul(Parser *p) {
    RushAstExpr *l = parse_unary(p);
    while (l && !p->had_error) {
        if (match(p, TOK_STAR)) l = make_bin(p, BIN_MUL, l, parse_unary(p));
        else if (match(p, TOK_SLASH)) l = make_bin(p, BIN_DIV, l, parse_unary(p));
        else if (match(p, TOK_PERCENT)) l = make_bin(p, BIN_MOD, l, parse_unary(p));
        else break;
    }
    return l;
}

static RushAstExpr *parse_add(Parser *p) {
    RushAstExpr *l = parse_mul(p);
    while (l && !p->had_error) {
        if (match(p, TOK_PLUS)) l = make_bin(p, BIN_ADD, l, parse_mul(p));
        else if (match(p, TOK_MINUS)) l = make_bin(p, BIN_SUB, l, parse_mul(p));
        else break;
    }
    return l;
}

static RushAstExpr *parse_shift(Parser *p) {
    RushAstExpr *l = parse_add(p);
    while (l && !p->had_error) {
        if (match(p, TOK_SHL)) l = make_bin(p, BIN_SHL, l, parse_add(p));
        else if (match(p, TOK_SHR)) l = make_bin(p, BIN_SHR, l, parse_add(p));
        else break;
    }
    return l;
}

static RushAstExpr *parse_bitand(Parser *p) {
    RushAstExpr *l = parse_shift(p);
    while (l && match(p, TOK_AMP)) {
        l = make_bin(p, BIN_BIT_AND, l, parse_shift(p));
    }
    return l;
}

static RushAstExpr *parse_bitxor(Parser *p) {
    RushAstExpr *l = parse_bitand(p);
    while (l && match(p, TOK_CARET)) {
        l = make_bin(p, BIN_BIT_XOR, l, parse_bitand(p));
    }
    return l;
}

static RushAstExpr *parse_cmp(Parser *p) {
    RushAstExpr *l = parse_bitxor(p);
    while (l && !p->had_error) {
        if (match(p, TOK_EQEQ)) l = make_bin(p, BIN_EQ, l, parse_bitxor(p));
        else if (match(p, TOK_NEQ)) l = make_bin(p, BIN_NEQ, l, parse_bitxor(p));
        else if (match(p, TOK_LT)) l = make_bin(p, BIN_LT, l, parse_bitxor(p));
        else if (match(p, TOK_LE)) l = make_bin(p, BIN_LE, l, parse_bitxor(p));
        else if (match(p, TOK_GT)) l = make_bin(p, BIN_GT, l, parse_bitxor(p));
        else if (match(p, TOK_GE)) l = make_bin(p, BIN_GE, l, parse_bitxor(p));
        else break;
    }
    return l;
}

static RushAstExpr *parse_and(Parser *p) {
    RushAstExpr *l = parse_cmp(p);
    while (l && (match(p, TOK_AMPAMP) || match(p, TOK_KW_AND))) {
        l = make_bin(p, BIN_AND, l, parse_cmp(p));
    }
    return l;
}

static RushAstExpr *parse_or(Parser *p) {
    RushAstExpr *l = parse_and(p);
    while (l && (match(p, TOK_PIPEPIPE) || match(p, TOK_KW_OR))) {
        l = make_bin(p, BIN_OR, l, parse_and(p));
    }
    return l;
}

static RushAstExpr *parse_coalesce(Parser *p) {
    RushAstExpr *l = parse_or(p);
    if (l && match(p, TOK_QQUESTION)) {
        RushAstExpr *r = parse_coalesce(p);
        RushAstExpr *e = NEW_AST(p, RushAstExpr);
        e->kind = EXPR_COALESCE;
        e->start = l->start;
        e->end = r ? r->end : l->end;
        e->u.binary.left = l;
        e->u.binary.right = r;
        return e;
    }
    return l;
}

static RushAstExpr *parse_pipe(Parser *p) {
    RushAstExpr *l = parse_coalesce(p);
    while (l && match(p, TOK_PIPE)) {
        RushAstExpr *r = parse_coalesce(p);
        RushAstExpr *e = NEW_AST(p, RushAstExpr);
        e->kind = EXPR_PIPE;
        e->start = l->start;
        e->end = r ? r->end : l->end;
        e->u.binary.left = l;
        e->u.binary.right = r;
        l = e;
    }
    return l;
}

static RushAstExpr *parse_expr(Parser *p) {
    RushAstExpr *l = parse_pipe(p);
    if (!l || p->had_error) {
        return l;
    }
    RushAssignOp aop;
    if (match(p, TOK_EQ)) aop = ASSIGN_EQ;
    else if (match(p, TOK_PLUS_EQ)) aop = ASSIGN_ADD;
    else if (match(p, TOK_MINUS_EQ)) aop = ASSIGN_SUB;
    else if (match(p, TOK_STAR_EQ)) aop = ASSIGN_MUL;
    else if (match(p, TOK_SLASH_EQ)) aop = ASSIGN_DIV;
    else if (match(p, TOK_PERCENT_EQ)) aop = ASSIGN_MOD;
    else return l;

    if (l->kind != EXPR_IDENT && l->kind != EXPR_MEMBER && l->kind != EXPR_INDEX) {
        fail_parse(p, cur(p), "Invalid assignment target");
        return NULL;
    }
    RushAstExpr *val = parse_expr(p);
    RushAstExpr *e = NEW_AST(p, RushAstExpr);
    e->kind = EXPR_ASSIGN;
    e->start = l->start;
    e->end = val ? val->end : l->end;
    e->u.assign.op = aop;
    e->u.assign.target = l;
    e->u.assign.value = val;
    return e;
}

static RushAstStmt *parse_var_decl(Parser *p, bool is_mut, bool is_const, uint32_t start) {
    if (!is_mut && !is_const && match(p, TOK_KW_MUT)) {
        is_mut = true;
    }
    RushAstPat *pat = parse_pat(p);
    if (!pat) return NULL;
    RushAstType *ann = NULL;
    if (match(p, TOK_COLON)) {
        ann = parse_type(p);
    }
    expect(p, TOK_EQ, "Expected '=' in binding declaration");
    RushAstExpr *init = parse_expr(p);
    RushAstStmt **else_stmts = NULL;
    size_t else_count = 0;
    if (match(p, TOK_KW_ELSE)) {
        else_stmts = parse_body_stmts(p, &else_count);
    }
    RushAstStmt *s = NEW_AST(p, RushAstStmt);
    s->kind = STMT_VAR_DECL;
    s->start = start;
    s->end = peek(p, -1)->end;
    s->u.var_decl.is_mut = is_mut;
    s->u.var_decl.is_const = is_const;
    s->u.var_decl.pat = pat;
    s->u.var_decl.type_ann = ann;
    s->u.var_decl.init = init;
    s->u.var_decl.else_stmts = else_stmts;
    s->u.var_decl.else_count = else_count;
    return s;
}

static RushAstStmt *parse_fn_decl(Parser *p, uint32_t start, bool is_async) {
    if (cur(p)->kind != TOK_IDENT) {
        fail_parse(p, cur(p), "Expected function name");
        return NULL;
    }
    const char *name = advance(p)->text;
    size_t cap = 4, n = 0;
    RushFnParam *params = malloc(cap * sizeof(RushFnParam));

    if (match(p, TOK_LPAREN)) {
        if (cur(p)->kind != TOK_RPAREN) {
            for (;;) {
                RushAstPat *pat = parse_pat(p);
                if (!pat) break;
                RushAstType *ann = NULL;
                if (match(p, TOK_COLON)) {
                    ann = parse_type(p);
                }
                if (n == cap) {
                    cap *= 2;
                    params = realloc(params, cap * sizeof(RushFnParam));
                }
                params[n++] = (RushFnParam){
                    .pat = pat,
                    .name = (pat->kind == PAT_BIND) ? pat->name : NULL,
                    .type_ann = ann,
                };
                if (!match(p, TOK_COMMA)) break;
                if (cur(p)->kind == TOK_RPAREN) break;
            }
        }
        expect(p, TOK_RPAREN, "Expected ')' after function parameters");
    } else {
        /* Bare space/comma-separated parameters until '->', ':', '{', or newline */
        while (cur(p)->kind == TOK_IDENT) {
            RushAstPat *pat = parse_pat(p);
            RushAstType *ann = NULL;
            if (match(p, TOK_COLON)) {
                ann = parse_type(p);
            }
            if (n == cap) {
                cap *= 2;
                params = realloc(params, cap * sizeof(RushFnParam));
            }
            params[n++] = (RushFnParam){
                .pat = pat,
                .name = (pat->kind == PAT_BIND) ? pat->name : NULL,
                .type_ann = ann,
            };
            match(p, TOK_COMMA);
        }
    }

    RushAstType *ret = NULL;
    if (match(p, TOK_ARROW)) {
        ret = parse_type(p);
    }
    size_t body_count = 0;
    RushAstStmt **body = parse_body_stmts(p, &body_count);

    RushAstStmt *s = NEW_AST(p, RushAstStmt);
    s->kind = STMT_FN_DECL;
    s->start = start;
    s->end = peek(p, -1)->end;
    s->u.fn_decl.name = name;
    s->u.fn_decl.params = NEW_ARR(p, RushFnParam, n);
    if (n > 0) memcpy(s->u.fn_decl.params, params, n * sizeof(RushFnParam));
    s->u.fn_decl.param_count = n;
    s->u.fn_decl.ret_type = ret;
    s->u.fn_decl.body = body;
    s->u.fn_decl.body_count = body_count;
    s->u.fn_decl.is_async = is_async;
    free(params);
    return s;
}

static RushAstStmt *parse_stmt(Parser *p) {
    skip_seps(p);
    const RushToken *t = cur(p);
    if (t->kind == TOK_EOF || t->kind == TOK_RBRACE || t->kind == TOK_DEDENT) {
        return NULL;
    }

    if (match(p, TOK_KW_LET)) {
        return parse_var_decl(p, false, false, t->start);
    }
    if (match(p, TOK_KW_CONST)) {
        return parse_var_decl(p, false, true, t->start);
    }
    if (match(p, TOK_KW_MUT)) {
        return parse_var_decl(p, true, false, t->start);
    }
    if (match(p, TOK_KW_ASYNC)) {
        expect(p, TOK_KW_FN, "Expected 'fn' after 'async'");
        return parse_fn_decl(p, t->start, true);
    }
    if (match(p, TOK_KW_FN)) {
        return parse_fn_decl(p, t->start, false);
    }
    if (match(p, TOK_KW_STRUCT)) {
        if (cur(p)->kind != TOK_IDENT) {
            fail_parse(p, cur(p), "Expected struct name");
            return NULL;
        }
        const char *name = advance(p)->text;
        expect(p, TOK_LBRACE, "Expected '{' in struct declaration");
        skip_seps(p);
        size_t cap = 8, n = 0;
        RushStructFieldDecl *fields = malloc(cap * sizeof(RushStructFieldDecl));
        while (cur(p)->kind != TOK_RBRACE && cur(p)->kind != TOK_EOF && !p->had_error) {
            if (cur(p)->kind != TOK_IDENT) {
                fail_parse(p, cur(p), "Expected field name in struct");
                break;
            }
            const char *fn = advance(p)->text;
            RushAstType *ft = NULL;
            if (match(p, TOK_COLON)) {
                ft = parse_type(p);
            }
            if (n == cap) {
                cap *= 2;
                fields = realloc(fields, cap * sizeof(RushStructFieldDecl));
            }
            fields[n++] = (RushStructFieldDecl){.name = fn, .type_ann = ft};
            if (match(p, TOK_COMMA)) {
                skip_seps(p);
            } else {
                skip_seps(p);
            }
        }
        expect(p, TOK_RBRACE, "Expected '}'");
        RushAstStmt *s = NEW_AST(p, RushAstStmt);
        s->kind = STMT_STRUCT_DECL;
        s->start = t->start;
        s->end = peek(p, -1)->end;
        s->u.struct_decl.name = name;
        s->u.struct_decl.fields = NEW_ARR(p, RushStructFieldDecl, n);
        if (n > 0) memcpy(s->u.struct_decl.fields, fields, n * sizeof(RushStructFieldDecl));
        s->u.struct_decl.field_count = n;
        free(fields);
        return s;
    }
    if (match(p, TOK_KW_ENUM)) {
        if (cur(p)->kind != TOK_IDENT) {
            fail_parse(p, cur(p), "Expected enum name");
            return NULL;
        }
        const char *name = advance(p)->text;
        expect(p, TOK_LBRACE, "Expected '{' in enum");
        skip_seps(p);
        size_t cap = 8, n = 0;
        RushEnumVariantDecl *vars = malloc(cap * sizeof(RushEnumVariantDecl));
        while (cur(p)->kind != TOK_RBRACE && cur(p)->kind != TOK_EOF && !p->had_error) {
            if (cur(p)->kind != TOK_IDENT) {
                fail_parse(p, cur(p), "Expected enum variant name");
                break;
            }
            const char *vn = advance(p)->text;
            size_t arity = 0;
            if (match(p, TOK_LPAREN)) {
                if (cur(p)->kind != TOK_RPAREN) {
                    for (;;) {
                        parse_type(p);
                        arity++;
                        if (!match(p, TOK_COMMA)) break;
                    }
                }
                expect(p, TOK_RPAREN, "Expected ')'");
            }
            if (n == cap) {
                cap *= 2;
                vars = realloc(vars, cap * sizeof(RushEnumVariantDecl));
            }
            vars[n++] = (RushEnumVariantDecl){.name = vn, .arity = arity};
            match(p, TOK_COMMA);
            skip_seps(p);
        }
        expect(p, TOK_RBRACE, "Expected '}'");
        RushAstStmt *s = NEW_AST(p, RushAstStmt);
        s->kind = STMT_ENUM_DECL;
        s->start = t->start;
        s->end = peek(p, -1)->end;
        s->u.enum_decl.name = name;
        s->u.enum_decl.variants = NEW_ARR(p, RushEnumVariantDecl, n);
        if (n > 0) memcpy(s->u.enum_decl.variants, vars, n * sizeof(RushEnumVariantDecl));
        s->u.enum_decl.variant_count = n;
        free(vars);
        return s;
    }
    if (match(p, TOK_KW_TYPE)) {
        if (cur(p)->kind == TOK_IDENT) advance(p);
        expect(p, TOK_EQ, "Expected '=' in type alias");
        parse_type(p);
        RushAstStmt *s = NEW_AST(p, RushAstStmt);
        s->kind = STMT_TYPE_DECL;
        s->start = t->start;
        s->end = peek(p, -1)->end;
        return s;
    }
    if (match(p, TOK_KW_REGION)) {
        const char *name = (cur(p)->kind == TOK_IDENT) ? advance(p)->text : "region";
        RushAstStmt *s = NEW_AST(p, RushAstStmt);
        s->kind = STMT_REGION;
        s->start = t->start;
        s->u.region_stmt.name = name;
        s->u.region_stmt.body = parse_body_stmts(p, &s->u.region_stmt.body_count);
        s->end = peek(p, -1)->end;
        return s;
    }
    if (match(p, TOK_KW_IMPORT)) {
        if (cur(p)->kind != TOK_IDENT && cur(p)->kind != TOK_STR) {
            fail_parse(p, cur(p), "Expected module name after import");
            return NULL;
        }
        const char *mname = advance(p)->text;
        RushAstStmt *s = NEW_AST(p, RushAstStmt);
        s->kind = STMT_IMPORT;
        s->start = t->start;
        s->end = peek(p, -1)->end;
        s->u.import_stmt.module_name = mname;
        s->u.import_stmt.alias = mname;
        return s;
    }
    if (match(p, TOK_KW_IF)) {
        RushAstExpr *if_e = parse_if_expr(p, t->start);
        RushAstStmt *s = NEW_AST(p, RushAstStmt);
        s->kind = STMT_EXPR;
        s->start = t->start;
        s->end = if_e ? if_e->end : t->end;
        s->u.expr = if_e;
        return s;
    }
    if (match(p, TOK_KW_WHILE)) {
        RushAstStmt *s = NEW_AST(p, RushAstStmt);
        s->kind = STMT_WHILE;
        s->start = t->start;
        s->u.while_stmt.cond = parse_expr(p);
        s->u.while_stmt.body = parse_body_stmts(p, &s->u.while_stmt.body_count);
        s->end = peek(p, -1)->end;
        return s;
    }
    if (match(p, TOK_KW_FOR)) {
        RushAstStmt *s = NEW_AST(p, RushAstStmt);
        s->kind = STMT_FOR;
        s->start = t->start;
        s->u.for_stmt.pat = parse_pat(p);
        expect(p, TOK_KW_IN, "Expected 'in' in for loop");
        s->u.for_stmt.iter = parse_expr(p);
        s->u.for_stmt.body = parse_body_stmts(p, &s->u.for_stmt.body_count);
        s->end = peek(p, -1)->end;
        return s;
    }
    if (match(p, TOK_KW_RETURN)) {
        RushAstStmt *s = NEW_AST(p, RushAstStmt);
        s->kind = STMT_RETURN;
        s->start = t->start;
        RushTokKind nk = cur(p)->kind;
        if (nk != TOK_NEWLINE && nk != TOK_SEMI && nk != TOK_RBRACE && nk != TOK_DEDENT && nk != TOK_EOF) {
            s->u.expr = parse_expr(p);
            s->end = s->u.expr ? s->u.expr->end : t->end;
        } else {
            s->end = t->end;
        }
        return s;
    }
    if (match(p, TOK_KW_BREAK)) {
        RushAstStmt *s = NEW_AST(p, RushAstStmt);
        s->kind = STMT_BREAK;
        s->start = t->start;
        s->end = t->end;
        return s;
    }
    if (match(p, TOK_KW_CONTINUE)) {
        RushAstStmt *s = NEW_AST(p, RushAstStmt);
        s->kind = STMT_CONTINUE;
        s->start = t->start;
        s->end = t->end;
        return s;
    }

    RushAstExpr *e = parse_expr(p);
    /* Command-style call: ident arg1 arg2 (at statement position without parens) */
    if (e && e->kind == EXPR_IDENT) {
        RushTokKind nk = cur(p)->kind;
        if (nk == TOK_STR || nk == TOK_INT || nk == TOK_FLOAT || nk == TOK_KW_TRUE ||
            nk == TOK_KW_FALSE || nk == TOK_IDENT) {
            size_t cap = 4, n = 0;
            RushAstExpr **args = malloc(cap * sizeof(RushAstExpr *));
            while (cur(p)->kind != TOK_NEWLINE && cur(p)->kind != TOK_SEMI &&
                   cur(p)->kind != TOK_RBRACE && cur(p)->kind != TOK_DEDENT &&
                   cur(p)->kind != TOK_EOF && !p->had_error) {
                RushAstExpr *a = parse_expr(p);
                if (!a) break;
                if (n == cap) {
                    cap *= 2;
                    args = realloc(args, cap * sizeof(RushAstExpr *));
                }
                args[n++] = a;
                match(p, TOK_COMMA);
            }
            RushAstExpr *call = NEW_AST(p, RushAstExpr);
            call->kind = EXPR_CALL;
            call->start = e->start;
            call->end = peek(p, -1)->end;
            call->u.call.callee = e;
            call->u.call.args = NEW_ARR(p, RushAstExpr *, n);
            if (n > 0) memcpy(call->u.call.args, args, n * sizeof(RushAstExpr *));
            call->u.call.argc = n;
            free(args);
            e = call;
        }
    }

    RushAstStmt *s = NEW_AST(p, RushAstStmt);
    s->kind = STMT_EXPR;
    s->start = e ? e->start : t->start;
    s->end = e ? e->end : t->end;
    s->u.expr = e;
    return s;
}

bool rush_parse(
    const RushTokenStream *ts,
    RushInterner *interner,
    RushAstProgram *out,
    char **out_error,
    uint32_t *out_err_pos
) {
    memset(out, 0, sizeof(*out));
    Parser p = {
        .toks = ts->tokens,
        .count = ts->count,
        .pos = 0,
        .interner = interner,
        .arena = NULL,
        .out_error = out_error,
        .out_err_pos = out_err_pos,
        .had_error = false,
        .depth = 0,
    };

    size_t cap = 16, n = 0;
    RushAstStmt **stmts = malloc(cap * sizeof(RushAstStmt *));
    for (;;) {
        skip_seps(&p);
        if (p.had_error || cur(&p)->kind == TOK_EOF) {
            break;
        }
        RushAstStmt *s = parse_stmt(&p);
        if (!s) {
            break;
        }
        if (n == cap) {
            cap *= 2;
            stmts = realloc(stmts, cap * sizeof(RushAstStmt *));
        }
        stmts[n++] = s;
    }

    if (p.had_error) {
        free(stmts);
        out->arena = p.arena;
        rush_ast_free(out);
        return false;
    }

    out->arena = p.arena;
    out->stmts = NEW_ARR(&p, RushAstStmt *, n);
    if (n > 0) memcpy(out->stmts, stmts, n * sizeof(RushAstStmt *));
    out->stmt_count = n;
    out->arena = p.arena;
    free(stmts);
    return true;
}

void rush_ast_free(RushAstProgram *prog) {
    RushAstChunkNode *node = prog->arena;
    while (node) {
        RushAstChunkNode *next = node->next;
        free(node);
        node = next;
    }
    prog->arena = NULL;
    prog->stmts = NULL;
    prog->stmt_count = 0;
}
