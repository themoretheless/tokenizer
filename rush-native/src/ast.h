#ifndef RUSH_AST_H
#define RUSH_AST_H

#include "intern.h"
#include "lexer.h"

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

typedef struct RushAstExpr RushAstExpr;
typedef struct RushAstStmt RushAstStmt;
typedef struct RushAstPat RushAstPat;
typedef struct RushAstType RushAstType;

struct RushAstType {
    const char *name;
    RushAstType **args;
    size_t arg_count;
};

typedef enum RushPatKind {
    PAT_WILDCARD = 0,
    PAT_BIND,
    PAT_INT,
    PAT_FLOAT,
    PAT_BOOL,
    PAT_NULL,
    PAT_STR,
    PAT_TUPLE,
    PAT_RECORD,
    PAT_VARIANT,
} RushPatKind;

typedef struct RushPatField {
    const char *key;
    RushAstPat *pat;
} RushPatField;

struct RushAstPat {
    RushPatKind kind;
    uint32_t start, end;
    const char *name; /* BIND or VARIANT tag or STR */
    size_t str_len;
    int64_t int_val;
    double float_val;
    bool bool_val;
    RushAstPat **items;
    size_t item_count;
    RushPatField *fields;
    size_t field_count;
};

typedef struct RushFnParam {
    RushAstPat *pat;
    const char *name;
    RushAstType *type_ann;
} RushFnParam;

typedef struct RushMatchArm {
    RushAstPat *pat;
    RushAstExpr *guard;
    RushAstExpr *value;
} RushMatchArm;

typedef struct RushRecordField {
    bool is_spread;
    const char *key;
    RushAstExpr *value;
} RushRecordField;

typedef enum RushExprKind {
    EXPR_NULL = 0,
    EXPR_BOOL,
    EXPR_INT,
    EXPR_FLOAT,
    EXPR_STR,
    EXPR_INTERP,
    EXPR_IDENT,
    EXPR_PLACEHOLDER, /* bare _ in pipeline stage */
    EXPR_LIST,
    EXPR_TUPLE,
    EXPR_RECORD,
    EXPR_STRUCT_LIT,
    EXPR_UNARY,
    EXPR_BINARY,
    EXPR_CALL,
    EXPR_MEMBER,
    EXPR_INDEX,
    EXPR_ASSIGN,
    EXPR_PIPE,
    EXPR_COALESCE,
    EXPR_LAMBDA,
    EXPR_AWAIT,
    EXPR_SPAWN,
    EXPR_IF,
    EXPR_IF_LET,
    EXPR_MATCH,
    EXPR_BLOCK,
} RushExprKind;

typedef enum RushAssignOp {
    ASSIGN_EQ = 0,
    ASSIGN_ADD,
    ASSIGN_SUB,
    ASSIGN_MUL,
    ASSIGN_DIV,
    ASSIGN_MOD,
} RushAssignOp;

typedef enum RushBinOp {
    BIN_ADD = 0,
    BIN_SUB,
    BIN_MUL,
    BIN_DIV,
    BIN_MOD,
    BIN_POW,
    BIN_EQ,
    BIN_NEQ,
    BIN_LT,
    BIN_LE,
    BIN_GT,
    BIN_GE,
    BIN_AND,
    BIN_OR,
    BIN_BIT_AND,
    BIN_BIT_XOR,
    BIN_SHL,
    BIN_SHR,
} RushBinOp;

typedef enum RushUnaryOp {
    UNARY_NEG = 0,
    UNARY_POS,
    UNARY_NOT,
    UNARY_BIT_NOT,
} RushUnaryOp;

struct RushAstExpr {
    RushExprKind kind;
    uint32_t start, end;
    union {
        bool bool_val;
        int64_t int_val;
        struct {
            double float_val;
            int64_t exact_int;
            bool is_int_like;
        } num;
        struct {
            const char *data;
            uint32_t len;
        } str;
        struct {
            RushAstExpr **parts;
            size_t count;
        } list;
        struct {
            RushRecordField *fields;
            size_t count;
            const char *struct_name;
        } rec;
        struct {
            RushUnaryOp op;
            RushAstExpr *operand;
        } unary;
        struct {
            RushBinOp op;
            RushAstExpr *left;
            RushAstExpr *right;
        } binary;
        struct {
            RushAstExpr *callee;
            RushAstExpr **args;
            size_t argc;
        } call;
        struct {
            RushAstExpr *obj;
            const char *name;
        } member;
        struct {
            RushAstExpr *obj;
            RushAstExpr *index;
        } index;
        struct {
            RushAssignOp op;
            RushAstExpr *target;
            RushAstExpr *value;
        } assign;
        struct {
            RushFnParam *params;
            size_t param_count;
            bool is_async;
            RushAstExpr *body_expr;
            RushAstStmt **body_stmts;
            size_t body_stmt_count;
        } lambda;
        struct {
            RushAstExpr *cond;
            RushAstPat *pat; /* for EXPR_IF_LET */
            RushAstStmt **then_stmts;
            size_t then_count;
            RushAstStmt **else_stmts;
            size_t else_count;
        } if_expr;
        struct {
            RushAstExpr *scrutinee;
            RushMatchArm *arms;
            size_t arm_count;
        } match_expr;
        struct {
            RushAstStmt **stmts;
            size_t count;
        } block;
    } u;
};

typedef enum RushStmtKind {
    STMT_EXPR = 0,
    STMT_VAR_DECL,
    STMT_FN_DECL,
    STMT_STRUCT_DECL,
    STMT_ENUM_DECL,
    STMT_TYPE_DECL,
    STMT_REGION,
    STMT_IMPORT,
    STMT_IF,
    STMT_IF_LET,
    STMT_WHILE,
    STMT_FOR,
    STMT_RETURN,
    STMT_BREAK,
    STMT_CONTINUE,
    STMT_BLOCK,
} RushStmtKind;

typedef struct RushStructFieldDecl {
    const char *name;
    RushAstType *type_ann;
} RushStructFieldDecl;

typedef struct RushEnumVariantDecl {
    const char *name;
    size_t arity;
} RushEnumVariantDecl;

struct RushAstStmt {
    RushStmtKind kind;
    uint32_t start, end;
    union {
        RushAstExpr *expr;
        struct {
            bool is_mut;
            bool is_const;
            RushAstPat *pat;
            RushAstType *type_ann;
            RushAstExpr *init;
            RushAstStmt **else_stmts;
            size_t else_count;
        } var_decl;
        struct {
            const char *name;
            RushFnParam *params;
            size_t param_count;
            RushAstType *ret_type;
            RushAstStmt **body;
            size_t body_count;
            bool is_async;
        } fn_decl;
        struct {
            const char *name;
            RushStructFieldDecl *fields;
            size_t field_count;
        } struct_decl;
        struct {
            const char *name;
            RushEnumVariantDecl *variants;
            size_t variant_count;
        } enum_decl;
        struct {
            const char *module_name;
            const char *alias;
        } import_stmt;
        struct {
            const char *name;
            RushAstStmt **body;
            size_t body_count;
        } region_stmt;
        struct {
            RushAstExpr *cond;
            RushAstPat *pat;
            RushAstStmt **then_stmts;
            size_t then_count;
            RushAstStmt **else_stmts;
            size_t else_count;
        } if_stmt;
        struct {
            RushAstExpr *cond;
            RushAstStmt **body;
            size_t body_count;
        } while_stmt;
        struct {
            RushAstPat *pat;
            RushAstExpr *iter;
            RushAstStmt **body;
            size_t body_count;
        } for_stmt;
        struct {
            RushAstStmt **stmts;
            size_t count;
        } block;
    } u;
};

typedef struct RushAstChunkNode {
    struct RushAstChunkNode *next;
    size_t used;
    size_t cap;
    alignas(16) uint8_t data[];
} RushAstChunkNode;

typedef struct RushAstProgram {
    RushAstStmt **stmts;
    size_t stmt_count;
    RushAstChunkNode *arena;
} RushAstProgram;

bool rush_parse(
    const RushTokenStream *ts,
    RushInterner *interner,
    RushAstProgram *out,
    char **out_error,
    uint32_t *out_err_pos
);

void rush_ast_free(RushAstProgram *prog);

#endif /* RUSH_AST_H */
