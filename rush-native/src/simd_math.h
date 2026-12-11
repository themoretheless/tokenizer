#ifndef RUSH_SIMD_MATH_H
#define RUSH_SIMD_MATH_H

#include "isa.h"

#include <stddef.h>
#include <stdint.h>

typedef struct RushVec {
    alignas(32) double v[4];
    uint32_t dim; /* 2, 3, or 4 */
    uint32_t _pad[3];
} RushVec;

typedef struct RushMat4 {
    alignas(64) double m[16]; /* column-major 4x4 */
} RushMat4;

static_assert(sizeof(RushVec) == 48 || sizeof(RushVec) == 64, "aligned RushVec");
static_assert(sizeof(RushMat4) == 128, "aligned RushMat4");

RushVec rush_vec2(double x, double y);
RushVec rush_vec3(double x, double y, double z);
RushVec rush_vec4(double x, double y, double z, double w);

RushVec rush_simd_vec_add(RushVec a, RushVec b);
RushVec rush_simd_vec_sub(RushVec a, RushVec b);
RushVec rush_simd_vec_mul(RushVec a, RushVec b);
RushVec rush_simd_vec_div(RushVec a, RushVec b);
RushVec rush_simd_vec_scale(RushVec a, double s);
RushVec rush_simd_vec_div_scalar(RushVec a, double s);
RushVec rush_simd_vec_neg(RushVec a);
RushVec rush_simd_vec_lerp(RushVec a, RushVec b, double t);
RushVec rush_simd_vec_clamp(RushVec a, RushVec lo, RushVec hi);
RushVec rush_simd_vec_normalize(RushVec a);
RushVec rush_simd_vec_cross(RushVec a, RushVec b);

double rush_simd_vec_dot(RushVec a, RushVec b);
double rush_simd_vec_length(RushVec a);
bool rush_vec_is_finite(RushVec a);

RushMat4 rush_mat4_identity(void);
RushMat4 rush_mat4_translation(RushVec t);
RushMat4 rush_mat4_scale(RushVec s);
RushMat4 rush_mat4_rot_x(double rad);
RushMat4 rush_mat4_rot_y(double rad);
RushMat4 rush_mat4_rot_z(double rad);
RushMat4 rush_simd_mat4_mul(const RushMat4 *a, const RushMat4 *b);
RushVec rush_simd_mat4_transform_point(const RushMat4 *m, RushVec p);
RushVec rush_simd_mat4_transform_vec(const RushMat4 *m, RushVec v);
void rush_simd_mat4_transform_batch(const RushMat4 *m, const RushVec *in, RushVec *out, size_t count);

/* Hardware bit operations via BMI/LZCNT/POPCNT or ARM64 CLZ/RBIT/CNT. */
RUSH_INLINE uint32_t rush_hw_popcnt64(uint64_t x) {
    return (uint32_t)__builtin_popcountll(x);
}

RUSH_INLINE uint32_t rush_hw_ctz64(uint64_t x) {
    return x ? (uint32_t)__builtin_ctzll(x) : 64u;
}

RUSH_INLINE uint32_t rush_hw_clz64(uint64_t x) {
    return x ? (uint32_t)__builtin_clzll(x) : 64u;
}

#endif /* RUSH_SIMD_MATH_H */
