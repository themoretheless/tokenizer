#include "simd_math.h"

#include <math.h>
#include <string.h>

RushVec rush_vec2(double x, double y) {
    return (RushVec){.v = {x, y, 0.0, 0.0}, .dim = 2, ._pad = {0, 0, 0}};
}

RushVec rush_vec3(double x, double y, double z) {
    return (RushVec){.v = {x, y, z, 0.0}, .dim = 3, ._pad = {0, 0, 0}};
}

RushVec rush_vec4(double x, double y, double z, double w) {
    return (RushVec){.v = {x, y, z, w}, .dim = 4, ._pad = {0, 0, 0}};
}

static inline void mask_tail(RushVec *r) {
    for (uint32_t i = r->dim; i < 4; i++) {
        r->v[i] = 0.0;
    }
}

RushVec rush_simd_vec_add(RushVec a, RushVec b) {
    RushVec out = {.dim = a.dim, ._pad = {0, 0, 0}};
#if RUSH_ARCH_ARM64
    float64x2_t a0 = vld1q_f64(&a.v[0]);
    float64x2_t b0 = vld1q_f64(&b.v[0]);
    vst1q_f64(&out.v[0], vaddq_f64(a0, b0));
    if (a.dim > 2) {
        float64x2_t a1 = vld1q_f64(&a.v[2]);
        float64x2_t b1 = vld1q_f64(&b.v[2]);
        vst1q_f64(&out.v[2], vaddq_f64(a1, b1));
    }
#elif RUSH_ARCH_X64
    __m256d va = _mm256_load_pd(a.v);
    __m256d vb = _mm256_load_pd(b.v);
    _mm256_store_pd(out.v, _mm256_add_pd(va, vb));
#else
    for (uint32_t i = 0; i < a.dim; i++) {
        out.v[i] = a.v[i] + b.v[i];
    }
#endif
    mask_tail(&out);
    return out;
}

RushVec rush_simd_vec_sub(RushVec a, RushVec b) {
    RushVec out = {.dim = a.dim, ._pad = {0, 0, 0}};
#if RUSH_ARCH_ARM64
    vst1q_f64(&out.v[0], vsubq_f64(vld1q_f64(&a.v[0]), vld1q_f64(&b.v[0])));
    if (a.dim > 2) {
        vst1q_f64(&out.v[2], vsubq_f64(vld1q_f64(&a.v[2]), vld1q_f64(&b.v[2])));
    }
#elif RUSH_ARCH_X64
    _mm256_store_pd(out.v, _mm256_sub_pd(_mm256_load_pd(a.v), _mm256_load_pd(b.v)));
#else
    for (uint32_t i = 0; i < a.dim; i++) {
        out.v[i] = a.v[i] - b.v[i];
    }
#endif
    mask_tail(&out);
    return out;
}

RushVec rush_simd_vec_mul(RushVec a, RushVec b) {
    RushVec out = {.dim = a.dim, ._pad = {0, 0, 0}};
#if RUSH_ARCH_ARM64
    vst1q_f64(&out.v[0], vmulq_f64(vld1q_f64(&a.v[0]), vld1q_f64(&b.v[0])));
    if (a.dim > 2) {
        vst1q_f64(&out.v[2], vmulq_f64(vld1q_f64(&a.v[2]), vld1q_f64(&b.v[2])));
    }
#elif RUSH_ARCH_X64
    _mm256_store_pd(out.v, _mm256_mul_pd(_mm256_load_pd(a.v), _mm256_load_pd(b.v)));
#else
    for (uint32_t i = 0; i < a.dim; i++) {
        out.v[i] = a.v[i] * b.v[i];
    }
#endif
    mask_tail(&out);
    return out;
}

RushVec rush_simd_vec_div(RushVec a, RushVec b) {
    RushVec out = {.dim = a.dim, ._pad = {0, 0, 0}};
#if RUSH_ARCH_ARM64
    vst1q_f64(&out.v[0], vdivq_f64(vld1q_f64(&a.v[0]), vld1q_f64(&b.v[0])));
    if (a.dim == 3) {
        out.v[2] = a.v[2] / b.v[2];
    } else if (a.dim == 4) {
        vst1q_f64(&out.v[2], vdivq_f64(vld1q_f64(&a.v[2]), vld1q_f64(&b.v[2])));
    }
#elif RUSH_ARCH_X64
    if (a.dim == 4) {
        _mm256_store_pd(out.v, _mm256_div_pd(_mm256_load_pd(a.v), _mm256_load_pd(b.v)));
    } else {
        for (uint32_t i = 0; i < a.dim; i++) {
            out.v[i] = a.v[i] / b.v[i];
        }
    }
#else
    for (uint32_t i = 0; i < a.dim; i++) {
        out.v[i] = a.v[i] / b.v[i];
    }
#endif
    mask_tail(&out);
    return out;
}

RushVec rush_simd_vec_scale(RushVec a, double s) {
    RushVec out = {.dim = a.dim, ._pad = {0, 0, 0}};
#if RUSH_ARCH_ARM64
    float64x2_t vs = vdupq_n_f64(s);
    vst1q_f64(&out.v[0], vmulq_f64(vld1q_f64(&a.v[0]), vs));
    if (a.dim > 2) {
        vst1q_f64(&out.v[2], vmulq_f64(vld1q_f64(&a.v[2]), vs));
    }
#elif RUSH_ARCH_X64
    _mm256_store_pd(out.v, _mm256_mul_pd(_mm256_load_pd(a.v), _mm256_set1_pd(s)));
#else
    for (uint32_t i = 0; i < a.dim; i++) {
        out.v[i] = a.v[i] * s;
    }
#endif
    mask_tail(&out);
    return out;
}

RushVec rush_simd_vec_div_scalar(RushVec a, double s) {
    RushVec out = {.dim = a.dim, ._pad = {0, 0, 0}};
#if RUSH_ARCH_ARM64
    float64x2_t vs = vdupq_n_f64(s);
    vst1q_f64(&out.v[0], vdivq_f64(vld1q_f64(&a.v[0]), vs));
    if (a.dim > 2) {
        vst1q_f64(&out.v[2], vdivq_f64(vld1q_f64(&a.v[2]), vs));
    }
#elif RUSH_ARCH_X64
    _mm256_store_pd(out.v, _mm256_div_pd(_mm256_load_pd(a.v), _mm256_set1_pd(s)));
#else
    for (uint32_t i = 0; i < a.dim; i++) {
        out.v[i] = a.v[i] / s;
    }
#endif
    mask_tail(&out);
    return out;
}

RushVec rush_simd_vec_neg(RushVec a) {
    RushVec out = {.dim = a.dim, ._pad = {0, 0, 0}};
#if RUSH_ARCH_ARM64
    vst1q_f64(&out.v[0], vnegq_f64(vld1q_f64(&a.v[0])));
    if (a.dim > 2) {
        vst1q_f64(&out.v[2], vnegq_f64(vld1q_f64(&a.v[2])));
    }
#elif RUSH_ARCH_X64
    _mm256_store_pd(out.v, _mm256_xor_pd(_mm256_load_pd(a.v), _mm256_set1_pd(-0.0)));
#else
    for (uint32_t i = 0; i < a.dim; i++) {
        out.v[i] = -a.v[i];
    }
#endif
    mask_tail(&out);
    return out;
}

RushVec rush_simd_vec_lerp(RushVec a, RushVec b, double t) {
    RushVec out = {.dim = a.dim, ._pad = {0, 0, 0}};
#if RUSH_ARCH_ARM64
    float64x2_t vt = vdupq_n_f64(t);
    float64x2_t a0 = vld1q_f64(&a.v[0]);
    float64x2_t d0 = vsubq_f64(vld1q_f64(&b.v[0]), a0);
    vst1q_f64(&out.v[0], vfmaq_f64(a0, d0, vt));
    if (a.dim > 2) {
        float64x2_t a1 = vld1q_f64(&a.v[2]);
        float64x2_t d1 = vsubq_f64(vld1q_f64(&b.v[2]), a1);
        vst1q_f64(&out.v[2], vfmaq_f64(a1, d1, vt));
    }
#elif RUSH_ARCH_X64
    __m256d va = _mm256_load_pd(a.v);
    __m256d vb = _mm256_load_pd(b.v);
    __m256d vt = _mm256_set1_pd(t);
    _mm256_store_pd(out.v, _mm256_fmadd_pd(_mm256_sub_pd(vb, va), vt, va));
#else
    for (uint32_t i = 0; i < a.dim; i++) {
        out.v[i] = a.v[i] + (b.v[i] - a.v[i]) * t;
    }
#endif
    mask_tail(&out);
    return out;
}

RushVec rush_simd_vec_clamp(RushVec a, RushVec lo, RushVec hi) {
    RushVec out = {.dim = a.dim, ._pad = {0, 0, 0}};
#if RUSH_ARCH_ARM64
    vst1q_f64(
        &out.v[0],
        vminnmq_f64(vmaxnmq_f64(vld1q_f64(&a.v[0]), vld1q_f64(&lo.v[0])), vld1q_f64(&hi.v[0]))
    );
    if (a.dim > 2) {
        vst1q_f64(
            &out.v[2],
            vminnmq_f64(vmaxnmq_f64(vld1q_f64(&a.v[2]), vld1q_f64(&lo.v[2])), vld1q_f64(&hi.v[2]))
        );
    }
#elif RUSH_ARCH_X64
    __m256d r = _mm256_min_pd(_mm256_max_pd(_mm256_load_pd(a.v), _mm256_load_pd(lo.v)), _mm256_load_pd(hi.v));
    _mm256_store_pd(out.v, r);
#else
    for (uint32_t i = 0; i < a.dim; i++) {
        double v = fmax(a.v[i], lo.v[i]);
        out.v[i] = fmin(v, hi.v[i]);
    }
#endif
    mask_tail(&out);
    return out;
}

double rush_simd_vec_dot(RushVec a, RushVec b) {
#if RUSH_ARCH_ARM64
    float64x2_t prod = vmulq_f64(vld1q_f64(&a.v[0]), vld1q_f64(&b.v[0]));
    if (a.dim == 2) {
        return vgetq_lane_f64(prod, 0) + vgetq_lane_f64(prod, 1);
    }
    if (a.dim == 3) {
        return vgetq_lane_f64(prod, 0) + vgetq_lane_f64(prod, 1) + a.v[2] * b.v[2];
    }
    float64x2_t acc = vfmaq_f64(prod, vld1q_f64(&a.v[2]), vld1q_f64(&b.v[2]));
    return vpaddd_f64(acc);
#elif RUSH_ARCH_X64
    __m256d p = _mm256_mul_pd(_mm256_load_pd(a.v), _mm256_load_pd(b.v));
    if (a.dim == 2) {
        __m128d lo = _mm256_castpd256_pd128(p);
        return lo[0] + lo[1];
    }
    if (a.dim == 3) {
        return p[0] + p[1] + p[2];
    }
    __m128d lo = _mm256_castpd256_pd128(p);
    __m128d hi = _mm256_extractf128_pd(p, 1);
    __m128d sum2 = _mm_add_pd(lo, hi);
    __m128d shuf = _mm_unpackhi_pd(sum2, sum2);
    return _mm_cvtsd_f64(_mm_add_sd(sum2, shuf));
#else
    double sum = 0.0;
    for (uint32_t i = 0; i < a.dim; i++) {
        sum += a.v[i] * b.v[i];
    }
    return sum;
#endif
}

double rush_simd_vec_length(RushVec a) {
    return sqrt(rush_simd_vec_dot(a, a));
}

RushVec rush_simd_vec_normalize(RushVec a) {
    double len = rush_simd_vec_length(a);
    if (len == 0.0 || !isfinite(len)) {
        return a;
    }
    return rush_simd_vec_scale(a, 1.0 / len);
}

RushVec rush_simd_vec_cross(RushVec a, RushVec b) {
    return rush_vec3(
        a.v[1] * b.v[2] - a.v[2] * b.v[1],
        a.v[2] * b.v[0] - a.v[0] * b.v[2],
        a.v[0] * b.v[1] - a.v[1] * b.v[0]
    );
}

bool rush_vec_is_finite(RushVec a) {
    for (uint32_t i = 0; i < a.dim; i++) {
        if (!isfinite(a.v[i])) {
            return false;
        }
    }
    return true;
}

RushMat4 rush_mat4_identity(void) {
    RushMat4 r = {.m = {0}};
    r.m[0] = r.m[5] = r.m[10] = r.m[15] = 1.0;
    return r;
}

RushMat4 rush_mat4_translation(RushVec t) {
    RushMat4 r = rush_mat4_identity();
    r.m[12] = t.v[0];
    r.m[13] = t.v[1];
    r.m[14] = t.v[2];
    return r;
}

RushMat4 rush_mat4_scale(RushVec s) {
    RushMat4 r = {.m = {0}};
    r.m[0] = s.v[0];
    r.m[5] = s.v[1];
    r.m[10] = s.v[2];
    r.m[15] = 1.0;
    return r;
}

RushMat4 rush_mat4_rot_x(double rad) {
    RushMat4 r = rush_mat4_identity();
    double c = cos(rad), s = sin(rad);
    r.m[5] = c;
    r.m[6] = s;
    r.m[9] = -s;
    r.m[10] = c;
    return r;
}

RushMat4 rush_mat4_rot_y(double rad) {
    RushMat4 r = rush_mat4_identity();
    double c = cos(rad), s = sin(rad);
    r.m[0] = c;
    r.m[2] = -s;
    r.m[8] = s;
    r.m[10] = c;
    return r;
}

RushMat4 rush_mat4_rot_z(double rad) {
    RushMat4 r = rush_mat4_identity();
    double c = cos(rad), s = sin(rad);
    r.m[0] = c;
    r.m[1] = s;
    r.m[4] = -s;
    r.m[5] = c;
    return r;
}

RushMat4 rush_simd_mat4_mul(const RushMat4 *a, const RushMat4 *b) {
    RushMat4 out;
#if RUSH_ARCH_ARM64
    float64x2_t a0_lo = vld1q_f64(&a->m[0]);
    float64x2_t a0_hi = vld1q_f64(&a->m[2]);
    float64x2_t a1_lo = vld1q_f64(&a->m[4]);
    float64x2_t a1_hi = vld1q_f64(&a->m[6]);
    float64x2_t a2_lo = vld1q_f64(&a->m[8]);
    float64x2_t a2_hi = vld1q_f64(&a->m[10]);
    float64x2_t a3_lo = vld1q_f64(&a->m[12]);
    float64x2_t a3_hi = vld1q_f64(&a->m[14]);

    for (size_t col = 0; col < 4; col++) {
        size_t o = col * 4;
        float64x2_t acc_lo = vmulq_f64(a0_lo, vdupq_n_f64(b->m[o + 0]));
        float64x2_t acc_hi = vmulq_f64(a0_hi, vdupq_n_f64(b->m[o + 0]));
        acc_lo = vfmaq_f64(acc_lo, a1_lo, vdupq_n_f64(b->m[o + 1]));
        acc_hi = vfmaq_f64(acc_hi, a1_hi, vdupq_n_f64(b->m[o + 1]));
        acc_lo = vfmaq_f64(acc_lo, a2_lo, vdupq_n_f64(b->m[o + 2]));
        acc_hi = vfmaq_f64(acc_hi, a2_hi, vdupq_n_f64(b->m[o + 2]));
        acc_lo = vfmaq_f64(acc_lo, a3_lo, vdupq_n_f64(b->m[o + 3]));
        acc_hi = vfmaq_f64(acc_hi, a3_hi, vdupq_n_f64(b->m[o + 3]));
        vst1q_f64(&out.m[o + 0], acc_lo);
        vst1q_f64(&out.m[o + 2], acc_hi);
    }
#elif RUSH_ARCH_X64
    __m256d c0 = _mm256_load_pd(&a->m[0]);
    __m256d c1 = _mm256_load_pd(&a->m[4]);
    __m256d c2 = _mm256_load_pd(&a->m[8]);
    __m256d c3 = _mm256_load_pd(&a->m[12]);
    for (size_t col = 0; col < 4; col++) {
        size_t o = col * 4;
        __m256d r = _mm256_mul_pd(c0, _mm256_set1_pd(b->m[o + 0]));
        r = _mm256_fmadd_pd(c1, _mm256_set1_pd(b->m[o + 1]), r);
        r = _mm256_fmadd_pd(c2, _mm256_set1_pd(b->m[o + 2]), r);
        r = _mm256_fmadd_pd(c3, _mm256_set1_pd(b->m[o + 3]), r);
        _mm256_store_pd(&out.m[o], r);
    }
#else
    for (size_t col = 0; col < 4; col++) {
        size_t o = col * 4;
        for (size_t row = 0; row < 4; row++) {
            out.m[o + row] = a->m[row] * b->m[o] + a->m[4 + row] * b->m[o + 1] +
                             a->m[8 + row] * b->m[o + 2] + a->m[12 + row] * b->m[o + 3];
        }
    }
#endif
    return out;
}

RushVec rush_simd_mat4_transform_point(const RushMat4 *m, RushVec p) {
    double px = p.v[0], py = p.v[1], pz = p.v[2];
    double res[4];
#if RUSH_ARCH_ARM64
    float64x2_t acc_lo = vfmaq_f64(
        vld1q_f64(&m->m[12]),
        vld1q_f64(&m->m[0]),
        vdupq_n_f64(px)
    );
    float64x2_t acc_hi = vfmaq_f64(
        vld1q_f64(&m->m[14]),
        vld1q_f64(&m->m[2]),
        vdupq_n_f64(px)
    );
    acc_lo = vfmaq_f64(acc_lo, vld1q_f64(&m->m[4]), vdupq_n_f64(py));
    acc_hi = vfmaq_f64(acc_hi, vld1q_f64(&m->m[6]), vdupq_n_f64(py));
    acc_lo = vfmaq_f64(acc_lo, vld1q_f64(&m->m[8]), vdupq_n_f64(pz));
    acc_hi = vfmaq_f64(acc_hi, vld1q_f64(&m->m[10]), vdupq_n_f64(pz));
    vst1q_f64(&res[0], acc_lo);
    vst1q_f64(&res[2], acc_hi);
#elif RUSH_ARCH_X64
    __m256d r = _mm256_fmadd_pd(_mm256_load_pd(&m->m[0]), _mm256_set1_pd(px), _mm256_load_pd(&m->m[12]));
    r = _mm256_fmadd_pd(_mm256_load_pd(&m->m[4]), _mm256_set1_pd(py), r);
    r = _mm256_fmadd_pd(_mm256_load_pd(&m->m[8]), _mm256_set1_pd(pz), r);
    _mm256_storeu_pd(res, r);
#else
    for (size_t i = 0; i < 4; i++) {
        res[i] = m->m[i] * px + m->m[4 + i] * py + m->m[8 + i] * pz + m->m[12 + i];
    }
#endif
    if (res[3] != 0.0 && res[3] != 1.0) {
        double inv = 1.0 / res[3];
        return rush_vec3(res[0] * inv, res[1] * inv, res[2] * inv);
    }
    return rush_vec3(res[0], res[1], res[2]);
}

RushVec rush_simd_mat4_transform_vec(const RushMat4 *m, RushVec v) {
    double vx = v.v[0], vy = v.v[1], vz = v.v[2];
    double res[4];
#if RUSH_ARCH_ARM64
    float64x2_t acc_lo = vmulq_f64(vld1q_f64(&m->m[0]), vdupq_n_f64(vx));
    float64x2_t acc_hi = vmulq_f64(vld1q_f64(&m->m[2]), vdupq_n_f64(vx));
    acc_lo = vfmaq_f64(acc_lo, vld1q_f64(&m->m[4]), vdupq_n_f64(vy));
    acc_hi = vfmaq_f64(acc_hi, vld1q_f64(&m->m[6]), vdupq_n_f64(vy));
    acc_lo = vfmaq_f64(acc_lo, vld1q_f64(&m->m[8]), vdupq_n_f64(vz));
    acc_hi = vfmaq_f64(acc_hi, vld1q_f64(&m->m[10]), vdupq_n_f64(vz));
    vst1q_f64(&res[0], acc_lo);
    vst1q_f64(&res[2], acc_hi);
#elif RUSH_ARCH_X64
    __m256d r = _mm256_mul_pd(_mm256_load_pd(&m->m[0]), _mm256_set1_pd(vx));
    r = _mm256_fmadd_pd(_mm256_load_pd(&m->m[4]), _mm256_set1_pd(vy), r);
    r = _mm256_fmadd_pd(_mm256_load_pd(&m->m[8]), _mm256_set1_pd(vz), r);
    _mm256_storeu_pd(res, r);
#else
    for (size_t i = 0; i < 4; i++) {
        res[i] = m->m[i] * vx + m->m[4 + i] * vy + m->m[8 + i] * vz;
    }
#endif
    return rush_vec3(res[0], res[1], res[2]);
}

void rush_simd_mat4_transform_batch(const RushMat4 *m, const RushVec *in, RushVec *out, size_t count) {
    for (size_t i = 0; i < count; i++) {
        out[i] = rush_simd_mat4_transform_point(m, in[i]);
    }
}
