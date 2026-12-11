#ifndef RUSH_VM_H
#define RUSH_VM_H

#include "bc.h"
#include "rush.h"
#include "runtime.h"
#include "value.h"

typedef struct RushVmCallFrame {
    RushObjClosure *closure;
    const RushChunk *chunk;
    size_t ip;
    size_t stack_base;
    RushObjUpval **cells;
    size_t cell_count;
} RushVmCallFrame;

typedef struct RushIterFrame {
    bool is_fast_range;
    double cur;
    double end;
    double step;
    RushVal seq_or_list;
    size_t index;
    struct RushIterFrame **sub;
} RushIterFrame;

typedef struct RushVm {
    RushBytecodeProgram *prog;
    RushHeap heap;
    RushLimits limits;
    uint64_t steps_left;

    RushVal *stack;
    size_t stack_len;
    size_t stack_cap;

    RushVmCallFrame *frames;
    size_t frame_count;
    size_t frame_cap;

    RushTaskGroup *group;

    size_t arena_depth;
    size_t arena_cells_used;
    size_t arena_cells_max;

    bool has_error;
    char error_msg[256];
    uint32_t err_start;
    uint32_t err_end;
} RushVm;

RushResult rush_vm_execute(RushBytecodeProgram *prog, RushLimits limits);

bool rush_vm_err(RushVm *vm, uint32_t s, uint32_t e, const char *msg);
bool rush_vm_invoke_callable(RushVm *vm, RushVal callee, const RushVal *args, size_t argc, RushVal *out, uint32_t s, uint32_t e);

#endif /* RUSH_VM_H */
