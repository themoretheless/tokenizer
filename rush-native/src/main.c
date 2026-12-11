#include "rush.h"

#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static char *slurp_file(const char *path) {
    FILE *f = fopen(path, "rb");
    if (!f) return NULL;
    fseek(f, 0, SEEK_END);
    long n = ftell(f);
    fseek(f, 0, SEEK_SET);
    char *buf = malloc((size_t)n + 1);
    if (!buf) { fclose(f); return NULL; }
    size_t rd = fread(buf, 1, (size_t)n, f);
    buf[rd] = '\0';
    fclose(f);
    return buf;
}

static void print_isa(void) {
    const RushIsaInfo *isa = rush_isa_detect();
    printf("Rush Native ISA Report\n");
    printf("  arch:        %s\n", isa->arch);
    printf("  cpu:         %s\n", isa->cpu_brand);
    printf("  modern_ok:   %s\n", isa->modern_ok ? "yes" : "no");
#if defined(__aarch64__)
    printf("  ARM64 ISA:   NEON=%d FMA=%d CRC32=%d LSE=%d LSE2=%d DotProd=%d I8MM=%d SME=%d SME2=%d JSCVT=%d FRINTTS=%d FlagM2=%d\n",
           isa->has_neon, isa->has_fma, isa->has_crc32, isa->has_lse, isa->has_lse2,
           isa->has_dotprod, isa->has_i8mm, isa->has_sme, isa->has_sme2,
           isa->has_jscvt, isa->has_frintts, isa->has_flagm2);
#elif defined(__x86_64__)
    printf("  x86-64 ISA:  AVX2=%d FMA3=%d BMI2=%d POPCNT=%d CRC32=%d AVX512F=%d\n",
           isa->has_avx2, isa->has_fma3, isa->has_bmi2, isa->has_popcnt,
           isa->has_crc32, isa->has_avx512f);
#elif defined(__arm__)
    printf("  ARM32 ISA:   NEON=%d (VM mode)\n", isa->has_neon);
#endif
}

static void usage(void) {
    fprintf(stderr,
            "Usage: rush [options] <script.r>\n"
            "  -e <expr>           Evaluate inline Rush source\n"
            "  --jit               Enable native JIT (default)\n"
            "  --no-jit            Force native computed-goto VM only\n"
            "  --disasm            Disassemble JIT-compiled machine code\n"
            "  --aot <out_bin>     Compile script to standalone native executable via clang\n"
            "  --check             Compile/check script without executing\n"
            "  --isa               Print detected modern CPU instructions\n"
            "  --steps <N>         Set execution step budget (default 1000000)\n"
            "  --depth <N>         Set max call stack depth (default 512)\n"
            "  --threads <N>       Set worker thread pool size (default CPU count)\n"
            "  --module <k=path>   Bind an import module file\n");
}

int main(int argc, char **argv) {
    const char *expr = NULL;
    const char *file = NULL;
    const char *aot_out = NULL;
    bool use_jit = true;
    bool disasm = false;
    bool check_only = false;
    bool show_isa = false;
    RushLimits limits = rush_limits_default(1000000ULL);

    RushModuleBinding mods[16];
    char *mod_srcs[16];
    size_t mod_count = 0;

    for (int i = 1; i < argc; i++) {
        if (strcmp(argv[i], "--isa") == 0) {
            show_isa = true;
        } else if (strcmp(argv[i], "--jit") == 0) {
            use_jit = true;
        } else if (strcmp(argv[i], "--no-jit") == 0) {
            use_jit = false;
        } else if (strcmp(argv[i], "--disasm") == 0) {
            disasm = true;
        } else if (strcmp(argv[i], "--check") == 0) {
            check_only = true;
        } else if (strcmp(argv[i], "-e") == 0 && i + 1 < argc) {
            expr = argv[++i];
        } else if (strcmp(argv[i], "--aot") == 0 && i + 1 < argc) {
            aot_out = argv[++i];
        } else if (strcmp(argv[i], "--steps") == 0 && i + 1 < argc) {
            limits.max_steps = strtoull(argv[++i], NULL, 10);
        } else if (strcmp(argv[i], "--depth") == 0 && i + 1 < argc) {
            limits.max_depth = (uint32_t)strtoul(argv[++i], NULL, 10);
        } else if (strcmp(argv[i], "--threads") == 0 && i + 1 < argc) {
            rush_runtime_set_threads((uint32_t)strtoul(argv[++i], NULL, 10));
        } else if (strcmp(argv[i], "--module") == 0 && i + 1 < argc && mod_count < 16) {
            const char *spec = argv[++i];
            const char *eq = strchr(spec, '=');
            if (!eq) { fprintf(stderr, "Invalid --module format: %s\n", spec); return 2; }
            size_t nlen = (size_t)(eq - spec);
            char *name = malloc(nlen + 1);
            memcpy(name, spec, nlen);
            name[nlen] = '\0';
            char *msrc = slurp_file(eq + 1);
            if (!msrc) { fprintf(stderr, "Failed to read module: %s\n", eq + 1); free(name); return 2; }
            mod_srcs[mod_count] = name;
            mods[mod_count] = (RushModuleBinding){.name = name, .source = msrc};
            mod_count++;
        } else if (strcmp(argv[i], "-h") == 0 || strcmp(argv[i], "--help") == 0) {
            usage();
            return 0;
        } else if (argv[i][0] != '-') {
            file = argv[i];
        } else {
            fprintf(stderr, "Unknown option: %s\n", argv[i]);
            usage();
            return 2;
        }
    }

    if (show_isa) {
        print_isa();
        if (!expr && !file) return 0;
    }

    char *owned_src = NULL;
    const char *src = expr;
    if (!src && file) {
        owned_src = slurp_file(file);
        if (!owned_src) { fprintf(stderr, "Cannot open '%s'\n", file); return 1; }
        src = owned_src;
    }
    if (!src) {
        usage();
        return 2;
    }

    char *err = NULL;
    RushProgram *prog = rush_compile(src, mods, mod_count, &err);
    for (size_t i = 0; i < mod_count; i++) {
        free(mod_srcs[i]);
        free((void *)mods[i].source);
    }
    free(owned_src);

    if (!prog) {
        fprintf(stderr, "Compile error: %s\n", err ? err : "unknown");
        free(err);
        return 1;
    }

    if (check_only) {
        rush_program_free(prog);
        return 0;
    }

    if (disasm) {
        char *asm_txt = rush_disasm(prog);
        if (asm_txt) {
            fputs(asm_txt, stdout);
            free(asm_txt);
        } else {
            fprintf(stderr, "; JIT not eligible for this program (uses VM)\n");
        }
        rush_program_free(prog);
        return 0;
    }

    if (aot_out) {
        char *aerr = NULL;
        if (!rush_aot_compile(prog, aot_out, &aerr)) {
            fprintf(stderr, "AOT error: %s\n", aerr ? aerr : "failed");
            free(aerr);
            rush_program_free(prog);
            return 1;
        }
        printf("Built native binary: %s\n", aot_out);
        rush_program_free(prog);
        return 0;
    }

    RushResult r = use_jit ? rush_exec_jit(prog, limits) : rush_exec_vm(prog, limits);
    int rc = 0;
    if (r.ok) {
        if (r.formatted) puts(r.formatted);
    } else {
        fprintf(stderr, "Runtime error: %s\n", r.error ? r.error : "unknown");
        rc = 1;
    }
    rush_result_free(&r);
    rush_program_free(prog);
    return rc;
}
