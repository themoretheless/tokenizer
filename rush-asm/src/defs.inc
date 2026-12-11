#ifndef RUSH_ASM_DEFS_INC
#define RUSH_ASM_DEFS_INC

// macOS ARM64 Darwin Verified System Constants
#define SYS_SC_NPROCESSORS_ONLN 58
#define SYS_CLOCK_MONOTONIC_RAW 4
#define SYS_O_RDONLY            0
#define SYS_SEEK_SET            0
#define SYS_SEEK_END            2
#define SYS_PROT_RWX            7
#define SYS_MAP_JIT_FLAGS       0x1802

// Pool & Concurrency Sizes
#define RUSH_MAX_WORKERS        32
#define RUSH_DEQUE_CAP          4096
#define RUSH_DEQUE_MASK         4095
#define RUSH_GLOBAL_CAP         16384
#define RUSH_GLOBAL_MASK        16383

// Worker Deque layout (size = 64 + 64 + 4096*16 = 65664 bytes, 64B aligned)
#define DQ_TOP_OFF              0
#define DQ_BOT_OFF              64
#define DQ_BUF_OFF              128
#define DQ_SIZE                 65664

// Structured Task Group layout (size = 128 bytes)
#define GRP_CANCEL_OFF          0
#define GRP_ACTIVE_OFF          4
#define GRP_CLEANUP_HEAD_OFF    8
#define GRP_SIZE                64

// Async JIT Task layout (size = 128 bytes, 64B aligned)
#define TASK_DONE_OFF           0
#define TASK_CANCEL_OFF         4
#define TASK_RESULT_OFF         8
#define TASK_GROUP_OFF          16
#define TASK_FN_OFF             24
#define TASK_ARG0_OFF           32
#define TASK_ARG1_OFF           40
#define TASK_ARG2_OFF           48
#define TASK_ARG3_OFF           56
#define TASK_NEXT_OFF           64
#define TASK_IS_FLOAT_OFF       72
#define TASK_CLAIMED_OFF        76
#define TASK_SIZE               128

// Lock-free Vyukov MPMC Channel layout (size = 256 bytes, 64B aligned)
#define CH_ENQ_OFF              0
#define CH_DEQ_OFF              64
#define CH_CLOSED_OFF           128
#define CH_CAP_OFF              136
#define CH_MASK_OFF             144
#define CH_SLOTS_OFF            152
#define CH_SIZE                 192
// Per slot (32 bytes): [0]=seq, [8]=val, [16]=present/tag
#define CH_SLOT_SIZE            32
#define CH_SLOT_SEQ_OFF         0
#define CH_SLOT_VAL_OFF         8

// Token layout (32 bytes):
// [0]=kind (u32), [4]=len (u32), [8]=ptr (const char*), [16]=i64_val / f64_bits (u64), [24]=pad/flags (u64)
#define TOK_KIND_OFF            0
#define TOK_LEN_OFF             4
#define TOK_PTR_OFF             8
#define TOK_VAL_OFF             16
#define TOK_EXTRA_OFF           24
#define TOK_SIZE                32

// Token Kinds
#define TOK_EOF                 0
#define TOK_INT                 1
#define TOK_FLOAT               2
#define TOK_IDENT               3

#define TOK_KW_FN               10
#define TOK_KW_ASYNC            11
#define TOK_KW_AWAIT            12
#define TOK_KW_SPAWN            13
#define TOK_KW_LET              14
#define TOK_KW_MUT              15
#define TOK_KW_CONST            16
#define TOK_KW_IF               17
#define TOK_KW_ELSE             18
#define TOK_KW_WHILE            19
#define TOK_KW_FOR              20
#define TOK_KW_IN               21
#define TOK_KW_RETURN           22
#define TOK_KW_BREAK            23
#define TOK_KW_TRUE             24
#define TOK_KW_FALSE            25

#define TOK_LPAREN              30
#define TOK_RPAREN              31
#define TOK_LBRACE              32
#define TOK_RBRACE              33
#define TOK_LBRACKET            34
#define TOK_RBRACKET            35
#define TOK_COMMA               36
#define TOK_SEMI                37
#define TOK_COLON               38
#define TOK_NEWLINE             39

#define TOK_PLUS                40
#define TOK_MINUS               41
#define TOK_STAR                42
#define TOK_SLASH               43
#define TOK_PERCENT             44
#define TOK_EQ                  45
#define TOK_EQEQ                46
#define TOK_NEQ                 47
#define TOK_LT                  48
#define TOK_LE                  49
#define TOK_GT                  50
#define TOK_GE                  51
#define TOK_AND                 52
#define TOK_OR                  53
#define TOK_BANG                54
#define TOK_PLUS_EQ             55
#define TOK_MINUS_EQ            56
#define TOK_STAR_EQ             57
#define TOK_SLASH_EQ            58
#define TOK_PIPE                59
#define TOK_FAT_ARROW           60
#define TOK_ARROW               61

// Expression / variable types in direct ARM64 JIT
#define TY_INT                  0
#define TY_FLOAT                1
#define TY_TASK_INT             2
#define TY_TASK_FLOAT           3
#define TY_CHAN                 4

// Par range kind
#define PAR_KIND_SUM_I64        0
#define PAR_KIND_SUM_F64        1
#define PAR_KIND_COUNT          2
#define PAR_KIND_FOR            3

// Eval result struct (32 bytes):
// [0]=ok (i64), [8]=type (i64), [16]=val_bits (u64), [24]=jit_bytes (u64)
#define RES_OK_OFF              0
#define RES_TY_OFF              8
#define RES_VAL_OFF             16
#define RES_BYTES_OFF           24
#define RES_SIZE                32

#endif // RUSH_ASM_DEFS_INC
