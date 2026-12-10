//! Explicit SIMD vector (`vec2`/`vec3`/`vec4`) and 4x4 matrix math using
//! NEON (`aarch64`) and AVX2+FMA (`x86_64`) intrinsics with scalar fallback.

#[inline]
pub(crate) fn vec_add(a: [f64; 4], b: [f64; 4], len: usize) -> [f64; 4] {
    let mut out = {
        #[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
        {
            // SAFETY: NEON is statically enabled by cfg.
            unsafe { vec_add_neon(a, b) }
        }
        #[cfg(target_arch = "x86_64")]
        {
            if cfg!(target_feature = "avx2") || std::arch::is_x86_feature_detected!("avx2") {
                // SAFETY: AVX2 availability verified.
                unsafe { vec_add_avx2(a, b) }
            } else {
                vec_add_scalar(a, b)
            }
        }
        #[cfg(not(any(
            all(target_arch = "aarch64", target_feature = "neon"),
            target_arch = "x86_64"
        )))]
        {
            vec_add_scalar(a, b)
        }
    };
    zero_unused_lanes(&mut out, len);
    out
}

#[inline]
pub(crate) fn vec_sub(a: [f64; 4], b: [f64; 4], len: usize) -> [f64; 4] {
    let mut out = {
        #[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
        {
            // SAFETY: NEON is statically enabled by cfg.
            unsafe { vec_sub_neon(a, b) }
        }
        #[cfg(target_arch = "x86_64")]
        {
            if cfg!(target_feature = "avx2") || std::arch::is_x86_feature_detected!("avx2") {
                // SAFETY: AVX2 availability verified.
                unsafe { vec_sub_avx2(a, b) }
            } else {
                vec_sub_scalar(a, b)
            }
        }
        #[cfg(not(any(
            all(target_arch = "aarch64", target_feature = "neon"),
            target_arch = "x86_64"
        )))]
        {
            vec_sub_scalar(a, b)
        }
    };
    zero_unused_lanes(&mut out, len);
    out
}

#[inline]
pub(crate) fn vec_scale(a: [f64; 4], s: f64, len: usize) -> [f64; 4] {
    let mut out = {
        #[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
        {
            // SAFETY: NEON is statically enabled by cfg.
            unsafe { vec_scale_neon(a, s) }
        }
        #[cfg(target_arch = "x86_64")]
        {
            if cfg!(target_feature = "avx2") || std::arch::is_x86_feature_detected!("avx2") {
                // SAFETY: AVX2 availability verified.
                unsafe { vec_scale_avx2(a, s) }
            } else {
                vec_scale_scalar(a, s)
            }
        }
        #[cfg(not(any(
            all(target_arch = "aarch64", target_feature = "neon"),
            target_arch = "x86_64"
        )))]
        {
            vec_scale_scalar(a, s)
        }
    };
    zero_unused_lanes(&mut out, len);
    out
}

#[inline]
pub(crate) fn vec_div_scalar(a: [f64; 4], s: f64, len: usize) -> [f64; 4] {
    let mut out = {
        #[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
        {
            // SAFETY: NEON is statically enabled by cfg.
            unsafe { vec_div_scalar_neon(a, s) }
        }
        #[cfg(target_arch = "x86_64")]
        {
            if cfg!(target_feature = "avx2") || std::arch::is_x86_feature_detected!("avx2") {
                // SAFETY: AVX2 availability verified.
                unsafe { vec_div_scalar_avx2(a, s) }
            } else {
                vec_div_scalar_scalar(a, s)
            }
        }
        #[cfg(not(any(
            all(target_arch = "aarch64", target_feature = "neon"),
            target_arch = "x86_64"
        )))]
        {
            vec_div_scalar_scalar(a, s)
        }
    };
    zero_unused_lanes(&mut out, len);
    out
}

#[inline]
pub(crate) fn vec_neg(a: [f64; 4], len: usize) -> [f64; 4] {
    let mut out = {
        #[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
        {
            // SAFETY: NEON is statically enabled by cfg.
            unsafe { vec_neg_neon(a) }
        }
        #[cfg(target_arch = "x86_64")]
        {
            if cfg!(target_feature = "avx2") || std::arch::is_x86_feature_detected!("avx2") {
                // SAFETY: AVX2 availability verified.
                unsafe { vec_neg_avx2(a) }
            } else {
                vec_neg_scalar(a)
            }
        }
        #[cfg(not(any(
            all(target_arch = "aarch64", target_feature = "neon"),
            target_arch = "x86_64"
        )))]
        {
            vec_neg_scalar(a)
        }
    };
    zero_unused_lanes(&mut out, len);
    out
}

#[inline]
pub(crate) fn vec_dot(a: [f64; 4], b: [f64; 4], len: usize) -> f64 {
    #[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
    {
        // SAFETY: NEON is statically enabled by cfg.
        return unsafe { vec_dot_neon(a, b, len) };
    }
    #[cfg(target_arch = "x86_64")]
    {
        if cfg!(target_feature = "avx2") || std::arch::is_x86_feature_detected!("avx2") {
            // SAFETY: AVX2 availability verified.
            return unsafe { vec_dot_avx2(a, b, len) };
        }
    }
    #[allow(unreachable_code)]
    vec_dot_scalar(a, b, len)
}

#[inline]
pub(crate) fn vec_lerp(a: [f64; 4], b: [f64; 4], t: f64, len: usize) -> [f64; 4] {
    let mut out = {
        #[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
        {
            // SAFETY: NEON is statically enabled by cfg.
            unsafe { vec_lerp_neon(a, b, t) }
        }
        #[cfg(target_arch = "x86_64")]
        {
            if cfg!(all(target_feature = "avx2", target_feature = "fma"))
                || (std::arch::is_x86_feature_detected!("avx2")
                    && std::arch::is_x86_feature_detected!("fma"))
            {
                // SAFETY: AVX2 + FMA availability verified.
                unsafe { vec_lerp_avx2(a, b, t) }
            } else {
                vec_lerp_scalar(a, b, t)
            }
        }
        #[cfg(not(any(
            all(target_arch = "aarch64", target_feature = "neon"),
            target_arch = "x86_64"
        )))]
        {
            vec_lerp_scalar(a, b, t)
        }
    };
    zero_unused_lanes(&mut out, len);
    out
}

#[inline]
pub(crate) fn mat4_mul(a: &[[f64; 4]; 4], b: &[[f64; 4]; 4]) -> [[f64; 4]; 4] {
    #[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
    {
        // SAFETY: NEON is statically enabled by cfg.
        return unsafe { mat4_mul_neon(a, b) };
    }
    #[cfg(target_arch = "x86_64")]
    {
        if cfg!(all(target_feature = "avx2", target_feature = "fma"))
            || (std::arch::is_x86_feature_detected!("avx2")
                && std::arch::is_x86_feature_detected!("fma"))
        {
            // SAFETY: AVX2 + FMA availability verified.
            return unsafe { mat4_mul_avx2(a, b) };
        }
    }
    #[allow(unreachable_code)]
    mat4_mul_scalar(a, b)
}

#[inline]
pub(crate) fn mat4_apply(m: &[[f64; 4]; 4], v: [f64; 4]) -> [f64; 4] {
    #[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
    {
        // SAFETY: NEON is statically enabled by cfg.
        return unsafe { mat4_apply_neon(m, v) };
    }
    #[cfg(target_arch = "x86_64")]
    {
        if cfg!(target_feature = "avx2") || std::arch::is_x86_feature_detected!("avx2") {
            // SAFETY: AVX2 availability verified.
            return unsafe { mat4_apply_avx2(m, v) };
        }
    }
    #[allow(unreachable_code)]
    mat4_apply_scalar(m, v)
}

#[inline(always)]
fn zero_unused_lanes(out: &mut [f64; 4], len: usize) {
    let clamped = len.min(4);
    for slot in &mut out[clamped..] {
        *slot = 0.0;
    }
}

#[allow(dead_code)]
#[inline]
fn vec_add_scalar(a: [f64; 4], b: [f64; 4]) -> [f64; 4] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2], a[3] + b[3]]
}

#[allow(dead_code)]
#[inline]
fn vec_sub_scalar(a: [f64; 4], b: [f64; 4]) -> [f64; 4] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2], a[3] - b[3]]
}

#[allow(dead_code)]
#[inline]
fn vec_scale_scalar(a: [f64; 4], s: f64) -> [f64; 4] {
    [a[0] * s, a[1] * s, a[2] * s, a[3] * s]
}

#[allow(dead_code)]
#[inline]
fn vec_div_scalar_scalar(a: [f64; 4], s: f64) -> [f64; 4] {
    [a[0] / s, a[1] / s, a[2] / s, a[3] / s]
}

#[allow(dead_code)]
#[inline]
fn vec_neg_scalar(a: [f64; 4]) -> [f64; 4] {
    [-a[0], -a[1], -a[2], -a[3]]
}

#[allow(dead_code)]
#[inline]
fn vec_dot_scalar(a: [f64; 4], b: [f64; 4], len: usize) -> f64 {
    match len {
        0 => 0.0,
        1 => a[0] * b[0],
        2 => a[0] * b[0] + a[1] * b[1],
        3 => a[0] * b[0] + a[1] * b[1] + a[2] * b[2],
        _ => a[0] * b[0] + a[1] * b[1] + a[2] * b[2] + a[3] * b[3],
    }
}

#[allow(dead_code)]
#[inline]
fn vec_lerp_scalar(a: [f64; 4], b: [f64; 4], t: f64) -> [f64; 4] {
    let omt = 1.0 - t;
    [
        a[0] * omt + b[0] * t,
        a[1] * omt + b[1] * t,
        a[2] * omt + b[2] * t,
        a[3] * omt + b[3] * t,
    ]
}

#[allow(dead_code)]
#[inline]
fn mat4_mul_scalar(a: &[[f64; 4]; 4], b: &[[f64; 4]; 4]) -> [[f64; 4]; 4] {
    let mut rows = [[0.0; 4]; 4];
    for (i, row) in rows.iter_mut().enumerate() {
        for (j, cell) in row.iter_mut().enumerate() {
            *cell = (0..4).map(|k| a[i][k] * b[k][j]).sum();
        }
    }
    rows
}

#[allow(dead_code)]
#[inline]
fn mat4_apply_scalar(m: &[[f64; 4]; 4], v: [f64; 4]) -> [f64; 4] {
    [
        m[0][0] * v[0] + m[0][1] * v[1] + m[0][2] * v[2] + m[0][3] * v[3],
        m[1][0] * v[0] + m[1][1] * v[1] + m[1][2] * v[2] + m[1][3] * v[3],
        m[2][0] * v[0] + m[2][1] * v[1] + m[2][2] * v[2] + m[2][3] * v[3],
        m[3][0] * v[0] + m[3][1] * v[1] + m[3][2] * v[2] + m[3][3] * v[3],
    ]
}

#[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
#[target_feature(enable = "neon")]
#[inline]
unsafe fn vec_add_neon(a: [f64; 4], b: [f64; 4]) -> [f64; 4] {
    use core::arch::aarch64::{vaddq_f64, vld1q_f64, vst1q_f64};
    let mut out = [0.0_f64; 4];
    unsafe {
        let a0 = vld1q_f64(a.as_ptr());
        let a1 = vld1q_f64(a.as_ptr().add(2));
        let b0 = vld1q_f64(b.as_ptr());
        let b1 = vld1q_f64(b.as_ptr().add(2));
        vst1q_f64(out.as_mut_ptr(), vaddq_f64(a0, b0));
        vst1q_f64(out.as_mut_ptr().add(2), vaddq_f64(a1, b1));
    }
    out
}

#[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
#[target_feature(enable = "neon")]
#[inline]
unsafe fn vec_sub_neon(a: [f64; 4], b: [f64; 4]) -> [f64; 4] {
    use core::arch::aarch64::{vld1q_f64, vst1q_f64, vsubq_f64};
    let mut out = [0.0_f64; 4];
    unsafe {
        let a0 = vld1q_f64(a.as_ptr());
        let a1 = vld1q_f64(a.as_ptr().add(2));
        let b0 = vld1q_f64(b.as_ptr());
        let b1 = vld1q_f64(b.as_ptr().add(2));
        vst1q_f64(out.as_mut_ptr(), vsubq_f64(a0, b0));
        vst1q_f64(out.as_mut_ptr().add(2), vsubq_f64(a1, b1));
    }
    out
}

#[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
#[target_feature(enable = "neon")]
#[inline]
unsafe fn vec_scale_neon(a: [f64; 4], s: f64) -> [f64; 4] {
    use core::arch::aarch64::{vdupq_n_f64, vld1q_f64, vmulq_f64, vst1q_f64};
    let mut out = [0.0_f64; 4];
    unsafe {
        let vs = vdupq_n_f64(s);
        let a0 = vld1q_f64(a.as_ptr());
        let a1 = vld1q_f64(a.as_ptr().add(2));
        vst1q_f64(out.as_mut_ptr(), vmulq_f64(a0, vs));
        vst1q_f64(out.as_mut_ptr().add(2), vmulq_f64(a1, vs));
    }
    out
}

#[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
#[target_feature(enable = "neon")]
#[inline]
unsafe fn vec_div_scalar_neon(a: [f64; 4], s: f64) -> [f64; 4] {
    use core::arch::aarch64::{vdivq_f64, vdupq_n_f64, vld1q_f64, vst1q_f64};
    let mut out = [0.0_f64; 4];
    unsafe {
        let vs = vdupq_n_f64(s);
        let a0 = vld1q_f64(a.as_ptr());
        let a1 = vld1q_f64(a.as_ptr().add(2));
        vst1q_f64(out.as_mut_ptr(), vdivq_f64(a0, vs));
        vst1q_f64(out.as_mut_ptr().add(2), vdivq_f64(a1, vs));
    }
    out
}

#[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
#[target_feature(enable = "neon")]
#[inline]
unsafe fn vec_neg_neon(a: [f64; 4]) -> [f64; 4] {
    use core::arch::aarch64::{vld1q_f64, vnegq_f64, vst1q_f64};
    let mut out = [0.0_f64; 4];
    unsafe {
        let a0 = vld1q_f64(a.as_ptr());
        let a1 = vld1q_f64(a.as_ptr().add(2));
        vst1q_f64(out.as_mut_ptr(), vnegq_f64(a0));
        vst1q_f64(out.as_mut_ptr().add(2), vnegq_f64(a1));
    }
    out
}

#[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
#[target_feature(enable = "neon")]
#[inline]
unsafe fn vec_dot_neon(a: [f64; 4], b: [f64; 4], len: usize) -> f64 {
    use core::arch::aarch64::{vaddq_f64, vgetq_lane_f64, vld1q_f64, vmulq_f64};
    unsafe {
        let p0 = vmulq_f64(vld1q_f64(a.as_ptr()), vld1q_f64(b.as_ptr()));
        match len {
            0 => 0.0,
            1 => vgetq_lane_f64(p0, 0),
            2 => vgetq_lane_f64(p0, 0) + vgetq_lane_f64(p0, 1),
            3 => vgetq_lane_f64(p0, 0) + vgetq_lane_f64(p0, 1) + a[2] * b[2],
            _ => {
                let p1 = vmulq_f64(vld1q_f64(a.as_ptr().add(2)), vld1q_f64(b.as_ptr().add(2)));
                let sum = vaddq_f64(p0, p1);
                vgetq_lane_f64(sum, 0) + vgetq_lane_f64(sum, 1)
            }
        }
    }
}

#[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
#[target_feature(enable = "neon")]
#[inline]
unsafe fn vec_lerp_neon(a: [f64; 4], b: [f64; 4], t: f64) -> [f64; 4] {
    use core::arch::aarch64::{vdupq_n_f64, vfmaq_f64, vld1q_f64, vmulq_f64, vst1q_f64};
    let mut out = [0.0_f64; 4];
    unsafe {
        let v_omt = vdupq_n_f64(1.0 - t);
        let v_t = vdupq_n_f64(t);
        let a0 = vld1q_f64(a.as_ptr());
        let a1 = vld1q_f64(a.as_ptr().add(2));
        let b0 = vld1q_f64(b.as_ptr());
        let b1 = vld1q_f64(b.as_ptr().add(2));
        vst1q_f64(out.as_mut_ptr(), vfmaq_f64(vmulq_f64(a0, v_omt), b0, v_t));
        vst1q_f64(
            out.as_mut_ptr().add(2),
            vfmaq_f64(vmulq_f64(a1, v_omt), b1, v_t),
        );
    }
    out
}

#[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
#[target_feature(enable = "neon")]
#[inline]
unsafe fn mat4_mul_neon(a: &[[f64; 4]; 4], b: &[[f64; 4]; 4]) -> [[f64; 4]; 4] {
    use core::arch::aarch64::{vdupq_n_f64, vfmaq_f64, vld1q_f64, vmulq_f64, vst1q_f64};
    let mut out = [[0.0_f64; 4]; 4];
    unsafe {
        let b0_lo = vld1q_f64(b[0].as_ptr());
        let b0_hi = vld1q_f64(b[0].as_ptr().add(2));
        let b1_lo = vld1q_f64(b[1].as_ptr());
        let b1_hi = vld1q_f64(b[1].as_ptr().add(2));
        let b2_lo = vld1q_f64(b[2].as_ptr());
        let b2_hi = vld1q_f64(b[2].as_ptr().add(2));
        let b3_lo = vld1q_f64(b[3].as_ptr());
        let b3_hi = vld1q_f64(b[3].as_ptr().add(2));

        for i in 0..4 {
            let a0 = vdupq_n_f64(a[i][0]);
            let a1 = vdupq_n_f64(a[i][1]);
            let a2 = vdupq_n_f64(a[i][2]);
            let a3 = vdupq_n_f64(a[i][3]);

            let lo = vfmaq_f64(
                vfmaq_f64(vfmaq_f64(vmulq_f64(a0, b0_lo), a1, b1_lo), a2, b2_lo),
                a3,
                b3_lo,
            );
            let hi = vfmaq_f64(
                vfmaq_f64(vfmaq_f64(vmulq_f64(a0, b0_hi), a1, b1_hi), a2, b2_hi),
                a3,
                b3_hi,
            );
            vst1q_f64(out[i].as_mut_ptr(), lo);
            vst1q_f64(out[i].as_mut_ptr().add(2), hi);
        }
    }
    out
}

#[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
#[target_feature(enable = "neon")]
#[inline]
unsafe fn mat4_apply_neon(m: &[[f64; 4]; 4], v: [f64; 4]) -> [f64; 4] {
    use core::arch::aarch64::{vaddq_f64, vgetq_lane_f64, vld1q_f64, vmulq_f64};
    unsafe {
        let v_lo = vld1q_f64(v.as_ptr());
        let v_hi = vld1q_f64(v.as_ptr().add(2));
        let mut out = [0.0_f64; 4];
        for i in 0..4 {
            let m_lo = vld1q_f64(m[i].as_ptr());
            let m_hi = vld1q_f64(m[i].as_ptr().add(2));
            let prod = vaddq_f64(vmulq_f64(m_lo, v_lo), vmulq_f64(m_hi, v_hi));
            out[i] = vgetq_lane_f64(prod, 0) + vgetq_lane_f64(prod, 1);
        }
        out
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
#[inline]
unsafe fn vec_add_avx2(a: [f64; 4], b: [f64; 4]) -> [f64; 4] {
    use core::arch::x86_64::{_mm256_add_pd, _mm256_loadu_pd, _mm256_storeu_pd};
    let mut out = [0.0_f64; 4];
    unsafe {
        let va = _mm256_loadu_pd(a.as_ptr());
        let vb = _mm256_loadu_pd(b.as_ptr());
        _mm256_storeu_pd(out.as_mut_ptr(), _mm256_add_pd(va, vb));
    }
    out
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
#[inline]
unsafe fn vec_sub_avx2(a: [f64; 4], b: [f64; 4]) -> [f64; 4] {
    use core::arch::x86_64::{_mm256_loadu_pd, _mm256_storeu_pd, _mm256_sub_pd};
    let mut out = [0.0_f64; 4];
    unsafe {
        let va = _mm256_loadu_pd(a.as_ptr());
        let vb = _mm256_loadu_pd(b.as_ptr());
        _mm256_storeu_pd(out.as_mut_ptr(), _mm256_sub_pd(va, vb));
    }
    out
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
#[inline]
unsafe fn vec_scale_avx2(a: [f64; 4], s: f64) -> [f64; 4] {
    use core::arch::x86_64::{_mm256_loadu_pd, _mm256_mul_pd, _mm256_set1_pd, _mm256_storeu_pd};
    let mut out = [0.0_f64; 4];
    unsafe {
        let va = _mm256_loadu_pd(a.as_ptr());
        let vs = _mm256_set1_pd(s);
        _mm256_storeu_pd(out.as_mut_ptr(), _mm256_mul_pd(va, vs));
    }
    out
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
#[inline]
unsafe fn vec_div_scalar_avx2(a: [f64; 4], s: f64) -> [f64; 4] {
    use core::arch::x86_64::{_mm256_div_pd, _mm256_loadu_pd, _mm256_set1_pd, _mm256_storeu_pd};
    let mut out = [0.0_f64; 4];
    unsafe {
        let va = _mm256_loadu_pd(a.as_ptr());
        let vs = _mm256_set1_pd(s);
        _mm256_storeu_pd(out.as_mut_ptr(), _mm256_div_pd(va, vs));
    }
    out
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
#[inline]
unsafe fn vec_neg_avx2(a: [f64; 4]) -> [f64; 4] {
    use core::arch::x86_64::{_mm256_loadu_pd, _mm256_set1_pd, _mm256_storeu_pd, _mm256_xor_pd};
    let mut out = [0.0_f64; 4];
    unsafe {
        let va = _mm256_loadu_pd(a.as_ptr());
        let sign = _mm256_set1_pd(-0.0);
        _mm256_storeu_pd(out.as_mut_ptr(), _mm256_xor_pd(va, sign));
    }
    out
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
#[inline]
unsafe fn vec_dot_avx2(a: [f64; 4], b: [f64; 4], len: usize) -> f64 {
    use core::arch::x86_64::{_mm256_loadu_pd, _mm256_mul_pd, _mm256_storeu_pd};
    let mut prod = [0.0_f64; 4];
    unsafe {
        let va = _mm256_loadu_pd(a.as_ptr());
        let vb = _mm256_loadu_pd(b.as_ptr());
        _mm256_storeu_pd(prod.as_mut_ptr(), _mm256_mul_pd(va, vb));
    }
    match len {
        0 => 0.0,
        1 => prod[0],
        2 => prod[0] + prod[1],
        3 => prod[0] + prod[1] + prod[2],
        _ => (prod[0] + prod[1]) + (prod[2] + prod[3]),
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
#[inline]
unsafe fn vec_lerp_avx2(a: [f64; 4], b: [f64; 4], t: f64) -> [f64; 4] {
    use core::arch::x86_64::{
        _mm256_fmadd_pd, _mm256_loadu_pd, _mm256_mul_pd, _mm256_set1_pd, _mm256_storeu_pd,
    };
    let mut out = [0.0_f64; 4];
    unsafe {
        let va = _mm256_loadu_pd(a.as_ptr());
        let vb = _mm256_loadu_pd(b.as_ptr());
        let v_omt = _mm256_set1_pd(1.0 - t);
        let v_t = _mm256_set1_pd(t);
        _mm256_storeu_pd(
            out.as_mut_ptr(),
            _mm256_fmadd_pd(vb, v_t, _mm256_mul_pd(va, v_omt)),
        );
    }
    out
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
#[inline]
unsafe fn mat4_mul_avx2(a: &[[f64; 4]; 4], b: &[[f64; 4]; 4]) -> [[f64; 4]; 4] {
    use core::arch::x86_64::{
        _mm256_fmadd_pd, _mm256_loadu_pd, _mm256_mul_pd, _mm256_set1_pd, _mm256_storeu_pd,
    };
    let mut out = [[0.0_f64; 4]; 4];
    unsafe {
        let b0 = _mm256_loadu_pd(b[0].as_ptr());
        let b1 = _mm256_loadu_pd(b[1].as_ptr());
        let b2 = _mm256_loadu_pd(b[2].as_ptr());
        let b3 = _mm256_loadu_pd(b[3].as_ptr());
        for i in 0..4 {
            let acc = _mm256_mul_pd(_mm256_set1_pd(a[i][0]), b0);
            let acc = _mm256_fmadd_pd(_mm256_set1_pd(a[i][1]), b1, acc);
            let acc = _mm256_fmadd_pd(_mm256_set1_pd(a[i][2]), b2, acc);
            let acc = _mm256_fmadd_pd(_mm256_set1_pd(a[i][3]), b3, acc);
            _mm256_storeu_pd(out[i].as_mut_ptr(), acc);
        }
    }
    out
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
#[inline]
unsafe fn mat4_apply_avx2(m: &[[f64; 4]; 4], v: [f64; 4]) -> [f64; 4] {
    use core::arch::x86_64::{_mm256_loadu_pd, _mm256_mul_pd, _mm256_storeu_pd};
    let mut out = [0.0_f64; 4];
    unsafe {
        let vv = _mm256_loadu_pd(v.as_ptr());
        let mut prod = [0.0_f64; 4];
        for i in 0..4 {
            let mr = _mm256_loadu_pd(m[i].as_ptr());
            _mm256_storeu_pd(prod.as_mut_ptr(), _mm256_mul_pd(mr, vv));
            out[i] = (prod[0] + prod[1]) + (prod[2] + prod[3]);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn simd_vector_math_matches_scalar() {
        let a = [1.5, -2.25, 3.75, -4.5];
        let b = [-0.5, 4.0, 2.25, 8.5];
        for len in 2..=4 {
            let mut sa = a;
            let mut sb = b;
            zero_unused_lanes(&mut sa, len);
            zero_unused_lanes(&mut sb, len);

            let mut expected_add = vec_add_scalar(sa, sb);
            zero_unused_lanes(&mut expected_add, len);
            assert_eq!(vec_add(sa, sb, len), expected_add);

            let mut expected_sub = vec_sub_scalar(sa, sb);
            zero_unused_lanes(&mut expected_sub, len);
            assert_eq!(vec_sub(sa, sb, len), expected_sub);

            let mut expected_scale = vec_scale_scalar(sa, 2.5);
            zero_unused_lanes(&mut expected_scale, len);
            assert_eq!(vec_scale(sa, 2.5, len), expected_scale);

            let mut expected_div = vec_div_scalar_scalar(sa, 2.0);
            zero_unused_lanes(&mut expected_div, len);
            assert_eq!(vec_div_scalar(sa, 2.0, len), expected_div);

            let mut expected_neg = vec_neg_scalar(sa);
            zero_unused_lanes(&mut expected_neg, len);
            assert_eq!(vec_neg(sa, len), expected_neg);

            let dot_simd = vec_dot(sa, sb, len);
            let dot_ref = vec_dot_scalar(sa, sb, len);
            assert!((dot_simd - dot_ref).abs() < 1e-12);

            let lerp_simd = vec_lerp(sa, sb, 0.35, len);
            let mut lerp_ref = vec_lerp_scalar(sa, sb, 0.35);
            zero_unused_lanes(&mut lerp_ref, len);
            for k in 0..4 {
                assert!((lerp_simd[k] - lerp_ref[k]).abs() < 1e-12);
            }
        }
        // Division by zero leaves unused lanes strictly 0.0 and active lanes non-finite.
        let dz = vec_div_scalar([1.0, 2.0, 0.0, 0.0], 0.0, 2);
        assert!(dz[0].is_infinite() && dz[1].is_infinite());
        assert_eq!(dz[2], 0.0);
        assert_eq!(dz[3], 0.0);
    }

    #[test]
    fn simd_matrix_math_matches_scalar() {
        let a = [
            [1.0, 2.0, 3.0, 4.0],
            [-0.5, 1.5, 0.25, 2.0],
            [0.0, -3.0, 1.0, 0.5],
            [0.25, 0.5, 0.75, 1.0],
        ];
        let b = [
            [2.0, 0.0, -1.0, 3.0],
            [1.0, 4.0, 0.5, -2.0],
            [-3.0, 2.0, 1.0, 0.0],
            [0.5, -1.0, 2.0, 4.0],
        ];
        let m_simd = mat4_mul(&a, &b);
        let m_ref = mat4_mul_scalar(&a, &b);
        for i in 0..4 {
            for j in 0..4 {
                assert!((m_simd[i][j] - m_ref[i][j]).abs() < 1e-12);
            }
        }

        let v = [1.25, -2.5, 3.0, 1.0];
        let p_simd = mat4_apply(&a, v);
        let p_ref = mat4_apply_scalar(&a, v);
        for i in 0..4 {
            assert!((p_simd[i] - p_ref[i]).abs() < 1e-12);
        }
    }
}
