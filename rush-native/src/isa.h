#ifndef RUSH_ISA_H
#define RUSH_ISA_H

#include "rush.h"

/* Compile-time modern ISA gate: refuse legacy baseline targets without SIMD/FMA/CRC32/LSE. */
#if defined(__aarch64__)
  #if !defined(__ARM_NEON)
    #error "rush-native requires ARM64 AdvSIMD (NEON)"
  #endif
  #if !defined(__ARM_FEATURE_FMA)
    #error "rush-native requires ARM64 hardware FMA (__ARM_FEATURE_FMA)"
  #endif
  #if !defined(__ARM_FEATURE_CRC32)
    #error "rush-native requires ARM64 hardware CRC32 (-mcpu=native or +crc)"
  #endif
  #include <arm_acle.h>
  #include <arm_neon.h>
  #define RUSH_ARCH_ARM64 1
  #define RUSH_ARCH_X64   0
  #define RUSH_ARCH_ARM32 0
#elif defined(__x86_64__)
  #if !defined(__AVX2__) || !defined(__FMA__) || !defined(__BMI2__) || !defined(__POPCNT__)
    #error "rush-native requires x86-64-v3 (AVX2 + FMA3 + BMI2 + POPCNT)"
  #endif
  #include <immintrin.h>
  #define RUSH_ARCH_ARM64 0
  #define RUSH_ARCH_X64   1
  #define RUSH_ARCH_ARM32 0
#elif defined(__arm__)
  #if defined(__ARM_NEON)
    #include <arm_neon.h>
  #endif
  #define RUSH_ARCH_ARM64 0
  #define RUSH_ARCH_X64   0
  #define RUSH_ARCH_ARM32 1
#else
  #error "rush-native supports only modern ARM64, x86-64-v3, or ARM32 CPUs"
#endif

#define RUSH_LIKELY(x)   __builtin_expect(!!(x), 1)
#define RUSH_UNLIKELY(x) __builtin_expect(!!(x), 0)
#define RUSH_INLINE      static inline __attribute__((always_inline))

void rush_isa_require_or_abort(void);

#endif /* RUSH_ISA_H */
