#ifndef RUSH_INTERN_H
#define RUSH_INTERN_H

#include "isa.h"

#include <stddef.h>
#include <stdint.h>

/* Hardware CRC32C hash using ARM64 __crc32cd/__crc32cb, x86_64 _mm_crc32_u64/_mm_crc32_u8,
 * or software CRC32C fallback on ARM32. */
#if RUSH_ARCH_ARM32
RUSH_INLINE uint32_t rush_sw_crc32c_u8(uint32_t crc, uint8_t b) {
    crc ^= b;
    for (int k = 0; k < 8; k++) {
        crc = (crc >> 1) ^ ((crc & 1u) ? 0x82F63B78u : 0u);
    }
    return crc;
}
#endif

RUSH_INLINE uint64_t rush_hw_hash_bytes(const void *ptr, size_t len) {
    const uint8_t *p = (const uint8_t *)ptr;
    uint64_t h1 = 0x9E3779B97F4A7C15ULL ^ (uint64_t)len;
    uint64_t h2 = 0xD1B54A32D192ED03ULL;
    size_t i = 0;

#if RUSH_ARCH_ARM64
    while (i + 8 <= len) {
        uint64_t w;
        __builtin_memcpy(&w, p + i, 8);
        h1 = __crc32cd((uint32_t)h1, w);
        h2 = __crc32cd((uint32_t)h2, w ^ h1);
        i += 8;
    }
    while (i < len) {
        h1 = __crc32cb((uint32_t)h1, p[i]);
        h2 = __crc32cb((uint32_t)h2, p[i] ^ (uint8_t)h1);
        i++;
    }
#elif RUSH_ARCH_X64
    while (i + 8 <= len) {
        uint64_t w;
        __builtin_memcpy(&w, p + i, 8);
        h1 = _mm_crc32_u64(h1, w);
        h2 = _mm_crc32_u64(h2, w ^ h1);
        i += 8;
    }
    while (i < len) {
        h1 = _mm_crc32_u8((uint32_t)h1, p[i]);
        h2 = _mm_crc32_u8((uint32_t)h2, p[i] ^ (uint8_t)h1);
        i++;
    }
#elif RUSH_ARCH_ARM32
    while (i < len) {
        h1 = rush_sw_crc32c_u8((uint32_t)h1, p[i]);
        h2 = rush_sw_crc32c_u8((uint32_t)h2, p[i] ^ (uint8_t)h1);
        i++;
    }
#endif
    uint64_t mix = (h1 << 32) | (h2 & 0xFFFFFFFFULL);
    return mix ? mix : 1ULL;
}

typedef struct RushInternEntry {
    uint64_t hash;
    uint32_t len;
    char *str;
} RushInternEntry;

typedef struct RushInterner {
    RushInternEntry *entries;
    uint32_t cap;
    uint32_t count;
} RushInterner;

void rush_interner_init(RushInterner *in);
void rush_interner_free(RushInterner *in);
const char *rush_intern_n(RushInterner *in, const char *s, size_t len);
const char *rush_intern(RushInterner *in, const char *s);
uint32_t rush_intern_id(RushInterner *in, const char *s, size_t len);
const char *rush_intern_from_id(const RushInterner *in, uint32_t id);

#endif /* RUSH_INTERN_H */
