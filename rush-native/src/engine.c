#include "aot.h"
#include "ast.h"
#include "bc.h"
#include "isa.h"
#include "jit.h"
#include "lexer.h"
#include "rush.h"
#include "vm.h"

#include <stdlib.h>
#include <string.h>

struct RushProgram {
    char *source;
    RushBytecodeProgram bc;
    RushJitModule *jit;
    bool jit_attempted;
};

RushProgram *rush_compile(
    const char *source,
    const RushModuleBinding *modules,
    size_t module_count,
    char **out_error
) {
    rush_isa_require_or_abort();
    if (!source) {
        if (out_error) *out_error = strdup("Null source");
        return NULL;
    }

    RushInterner interner = {0};
    rush_interner_init(&interner);

    RushTokenStream ts = {0};
    uint32_t err_pos = 0;
    if (!rush_lex(source, strlen(source), &interner, &ts, out_error, &err_pos)) {
        rush_interner_free(&interner);
        return NULL;
    }

    RushAstProgram ast = {0};
    if (!rush_parse(&ts, &interner, &ast, out_error, &err_pos)) {
        rush_tokens_free(&ts);
        rush_interner_free(&interner);
        return NULL;
    }
    rush_tokens_free(&ts);

    RushBytecodeProgram bc = {0};
    if (!rush_bc_compile(&ast, &interner, modules, module_count, &bc, out_error, &err_pos)) {
        rush_ast_free(&ast);
        rush_interner_free(&interner);
        return NULL;
    }
    rush_ast_free(&ast);

    RushProgram *prog = calloc(1, sizeof(RushProgram));
    prog->source = strdup(source);
    prog->bc = bc;
    return prog;
}

#if !RUSH_ARCH_ARM64 && !RUSH_ARCH_X64
void rush_jit_module_free(RushJitModule *mod) {
    (void)mod;
}
#endif

void rush_program_free(RushProgram *prog) {
    if (!prog) return;
    if (prog->jit) rush_jit_module_free(prog->jit);
    rush_bc_free(&prog->bc);
    free(prog->source);
    free(prog);
}

bool rush_compile_jit(RushProgram *prog) {
    if (!prog) return false;
    if (prog->jit) return true;
    if (prog->jit_attempted) return false;
    prog->jit_attempted = true;

    JitProgramPlan *plan = rush_jit_analyze(&prog->bc);
    if (!plan) return false;

#if RUSH_ARCH_ARM64
    prog->jit = rush_jit_compile_arm64(plan);
#elif RUSH_ARCH_X64
    prog->jit = rush_jit_compile_x64(plan);
#endif
    if (!prog->jit) {
        rush_jit_plan_free(plan);
        return false;
    }
    return true;
}

bool rush_jit_supported(const RushProgram *prog) {
    return prog && prog->jit != NULL;
}

uint32_t rush_jit_fn_count(const RushProgram *prog) {
    return (prog && prog->jit) ? (uint32_t)prog->jit->fn_count : 0u;
}

size_t rush_jit_code_bytes(const RushProgram *prog) {
    return (prog && prog->jit) ? prog->jit->code_bytes : 0u;
}

RushResult rush_exec_jit(RushProgram *prog, RushLimits limits) {
    if (!prog) {
        return (RushResult){.ok = false, .error = strdup("Null program")};
    }
    if (rush_compile_jit(prog)) {
        return rush_jit_execute(prog->jit, limits);
    }
    return rush_vm_execute(&prog->bc, limits);
}

RushResult rush_exec_vm(RushProgram *prog, RushLimits limits) {
    if (!prog) {
        return (RushResult){.ok = false, .error = strdup("Null program")};
    }
    return rush_vm_execute(&prog->bc, limits);
}

RushResult rush_eval(const char *source, RushLimits limits, bool allow_jit) {
    char *err = NULL;
    RushProgram *p = rush_compile(source, NULL, 0, &err);
    if (!p) {
        return (RushResult){.ok = false, .error = err ? err : strdup("Compile error")};
    }
    RushResult r = allow_jit ? rush_exec_jit(p, limits) : rush_exec_vm(p, limits);
    rush_program_free(p);
    return r;
}

char *rush_disasm(RushProgram *prog) {
    if (!prog || !rush_compile_jit(prog)) return NULL;
#if RUSH_ARCH_ARM64
    return rush_disasm_arm64(prog->jit);
#elif RUSH_ARCH_X64
    return strdup("; x86-64-v3 JIT module\n");
#else
    return strdup("; VM-only target (no native JIT)\n");
#endif
}

bool rush_aot_compile(RushProgram *prog, const char *output_path, char **out_error) {
    if (!prog || !output_path) return false;
    JitProgramPlan *tmp_plan = NULL;
    const JitProgramPlan *plan = prog->jit ? prog->jit->plan : (tmp_plan = rush_jit_analyze(&prog->bc));
    bool ok = rush_aot_emit_and_build(prog->source, &prog->bc, plan, output_path, out_error);
    if (tmp_plan) rush_jit_plan_free(tmp_plan);
    return ok;
}
