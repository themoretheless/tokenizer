#ifndef RUSH_AOT_H
#define RUSH_AOT_H

#include "bc.h"
#include "jit.h"

#include <stdbool.h>

bool rush_aot_emit_and_build(
    const char *source,
    const RushBytecodeProgram *bc,
    const JitProgramPlan *plan,
    const char *output_path,
    char **out_error
);

#endif /* RUSH_AOT_H */
