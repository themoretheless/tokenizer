#include "isa.h"

#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#if defined(__APPLE__)
  #include <sys/sysctl.h>
#endif

#if RUSH_ARCH_X64
  #include <cpuid.h>
#endif

#if defined(__APPLE__) && RUSH_ARCH_ARM64
static bool sysctl_bool(const char *name) {
    int val = 0;
    size_t sz = sizeof(val);
    if (sysctlbyname(name, &val, &sz, NULL, 0) == 0) {
        return val != 0;
    }
    return false;
}
#endif

const RushIsaInfo *rush_isa_detect(void) {
    static RushIsaInfo info;
    static bool initialized = false;
    static char brand[128] = "unknown";

    if (initialized) {
        return &info;
    }

#if defined(__APPLE__)
    size_t bsz = sizeof(brand);
    if (sysctlbyname("machdep.cpu.brand_string", brand, &bsz, NULL, 0) != 0) {
        snprintf(brand, sizeof(brand), "Apple Silicon");
    }
#endif

#if RUSH_ARCH_ARM64
    info.arch = "arm64";
    info.cpu_brand = brand;
  #if defined(__APPLE__)
    info.has_neon = sysctl_bool("hw.optional.arm.AdvSIMD") || sysctl_bool("hw.optional.neon");
    info.has_fma = true; /* mandatory in AArch64 FP */
    info.has_crc32 = sysctl_bool("hw.optional.arm.FEAT_CRC32") || sysctl_bool("hw.optional.armv8_crc32");
    info.has_lse = sysctl_bool("hw.optional.arm.FEAT_LSE") || sysctl_bool("hw.optional.armv8_1_atomics");
    info.has_lse2 = sysctl_bool("hw.optional.arm.FEAT_LSE2");
    info.has_dotprod = sysctl_bool("hw.optional.arm.FEAT_DotProd");
    info.has_i8mm = sysctl_bool("hw.optional.arm.FEAT_I8MM");
    info.has_sme = sysctl_bool("hw.optional.arm.FEAT_SME");
    info.has_sme2 = sysctl_bool("hw.optional.arm.FEAT_SME2");
    info.has_jscvt = sysctl_bool("hw.optional.arm.FEAT_JSCVT");
    info.has_frintts = sysctl_bool("hw.optional.arm.FEAT_FRINTTS");
    info.has_flagm2 = sysctl_bool("hw.optional.arm.FEAT_FlagM2");
  #else
    info.has_neon = true;
    info.has_fma = true;
    info.has_crc32 = true;
    info.has_lse = true;
  #endif
    info.modern_ok = info.has_neon && info.has_fma && info.has_crc32 && info.has_lse;
#elif RUSH_ARCH_X64
    info.arch = "x86_64";
    info.cpu_brand = brand;
    unsigned int eax = 0, ebx = 0, ecx = 0, edx = 0;
    if (__get_cpuid(1, &eax, &ebx, &ecx, &edx)) {
        info.has_fma3 = (ecx & (1u << 12)) != 0;
        info.has_popcnt = (ecx & (1u << 23)) != 0;
        info.has_crc32 = (ecx & (1u << 20)) != 0;
    }
    if (__get_cpuid_count(7, 0, &eax, &ebx, &ecx, &edx)) {
        info.has_avx2 = (ebx & (1u << 5)) != 0;
        info.has_bmi2 = (ebx & (1u << 8)) != 0;
        info.has_avx512f = (ebx & (1u << 16)) != 0;
    }
    info.modern_ok = info.has_avx2 && info.has_fma3 && info.has_bmi2 && info.has_popcnt;
#elif RUSH_ARCH_ARM32
    info.arch = "arm32";
    snprintf(brand, sizeof(brand), "ARMv7 32-bit");
    info.cpu_brand = brand;
  #if defined(__ARM_NEON)
    info.has_neon = true;
  #else
    info.has_neon = false;
  #endif
    info.modern_ok = true;
#endif
    initialized = true;
    return &info;
}

void rush_isa_require_or_abort(void) {
    const RushIsaInfo *isa = rush_isa_detect();
    if (RUSH_UNLIKELY(!isa->modern_ok)) {
        fprintf(
            stderr,
            "rush-native: CPU '%s' (%s) lacks required modern ISA extensions\n",
            isa->cpu_brand,
            isa->arch
        );
        abort();
    }
}
