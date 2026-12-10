//! Platform SIMD byte scanners (NEON on `aarch64`, AVX2 on `x86_64`) with
//! safe `u64` SWAR fallback from `themoretheless_tokenizer_core::scan`.

use themoretheless_tokenizer_core::scan as swar;

/// Advances `start` past contiguous ASCII whitespace (`' '`, `'\t'`, `'\n'`, `'\x0c'`, `'\r'`).
#[inline]
#[must_use]
pub(crate) fn skip_ascii_whitespace(bytes: &[u8], start: usize) -> usize {
    if start >= bytes.len() {
        return bytes.len();
    }
    #[cfg(all(
        target_arch = "aarch64",
        target_endian = "little",
        target_feature = "neon"
    ))]
    {
        // SAFETY: NEON is statically enabled by cfg and `start < bytes.len()`.
        return unsafe { skip_ascii_whitespace_neon(bytes, start) };
    }
    #[cfg(target_arch = "x86_64")]
    {
        if cfg!(target_feature = "avx2") || std::arch::is_x86_feature_detected!("avx2") {
            // SAFETY: AVX2 availability was just verified.
            return unsafe { skip_ascii_whitespace_avx2(bytes, start) };
        }
    }
    #[allow(unreachable_code)]
    swar::skip_ascii_whitespace(bytes, start)
}

/// Returns the byte offset of the first `'\n'` or `'\r'` at or after `start`, or `bytes.len()`.
#[inline]
#[must_use]
pub(crate) fn find_line_break(bytes: &[u8], start: usize) -> usize {
    if start >= bytes.len() {
        return bytes.len();
    }
    #[cfg(all(
        target_arch = "aarch64",
        target_endian = "little",
        target_feature = "neon"
    ))]
    {
        // SAFETY: NEON is statically enabled by cfg and `start < bytes.len()`.
        return unsafe { find_line_break_neon(bytes, start) };
    }
    #[cfg(target_arch = "x86_64")]
    {
        if cfg!(target_feature = "avx2") || std::arch::is_x86_feature_detected!("avx2") {
            // SAFETY: AVX2 availability was just verified.
            return unsafe { find_line_break_avx2(bytes, start) };
        }
    }
    #[allow(unreachable_code)]
    swar::find_line_break(bytes, start)
}

/// Returns the byte offset of the first `quote`, `'\\'`, `'\n'`, or `'\r'` at or after `start`,
/// or `bytes.len()`.
#[inline]
#[must_use]
pub(crate) fn scan_plain_string(bytes: &[u8], start: usize, quote: u8) -> usize {
    if start >= bytes.len() {
        return bytes.len();
    }
    #[cfg(all(
        target_arch = "aarch64",
        target_endian = "little",
        target_feature = "neon"
    ))]
    {
        // SAFETY: NEON is statically enabled by cfg and `start < bytes.len()`.
        return unsafe { scan_plain_string_neon(bytes, start, quote) };
    }
    #[cfg(target_arch = "x86_64")]
    {
        if cfg!(target_feature = "avx2") || std::arch::is_x86_feature_detected!("avx2") {
            // SAFETY: AVX2 availability was just verified.
            return unsafe { scan_plain_string_avx2(bytes, start, quote) };
        }
    }
    #[allow(unreachable_code)]
    swar::scan_plain_string(bytes, start, quote)
}

/// Advances `start` past contiguous ASCII identifier continuation bytes (`[A-Za-z0-9_]`).
#[inline]
#[must_use]
pub(crate) fn skip_ascii_ident_continue(bytes: &[u8], start: usize) -> usize {
    if start >= bytes.len() {
        return bytes.len();
    }
    #[cfg(all(
        target_arch = "aarch64",
        target_endian = "little",
        target_feature = "neon"
    ))]
    {
        // SAFETY: NEON is statically enabled by cfg and `start < bytes.len()`.
        return unsafe { skip_ascii_ident_continue_neon(bytes, start) };
    }
    #[cfg(target_arch = "x86_64")]
    {
        if cfg!(target_feature = "avx2") || std::arch::is_x86_feature_detected!("avx2") {
            // SAFETY: AVX2 availability was just verified.
            return unsafe { skip_ascii_ident_continue_avx2(bytes, start) };
        }
    }
    #[allow(unreachable_code)]
    swar::skip_ascii_ident_continue(bytes, start)
}

#[cfg(all(
    target_arch = "aarch64",
    target_endian = "little",
    target_feature = "neon"
))]
#[target_feature(enable = "neon")]
#[inline]
fn first_nonzero_lane_neon(mask: core::arch::aarch64::uint8x16_t) -> usize {
    use core::arch::aarch64::{vgetq_lane_u64, vreinterpretq_u64_u8};
    let u64s = vreinterpretq_u64_u8(mask);
    let lo = vgetq_lane_u64(u64s, 0);
    if lo != 0 {
        return (lo.trailing_zeros() as usize) >> 3;
    }
    let hi = vgetq_lane_u64(u64s, 1);
    8 + ((hi.trailing_zeros() as usize) >> 3)
}

#[cfg(all(
    target_arch = "aarch64",
    target_endian = "little",
    target_feature = "neon"
))]
#[target_feature(enable = "neon")]
unsafe fn skip_ascii_whitespace_neon(bytes: &[u8], mut i: usize) -> usize {
    use core::arch::aarch64::{vceqq_u8, vdupq_n_u8, vld1q_u8, vmaxvq_u8, vmvnq_u8, vorrq_u8};
    unsafe {
        let sp = vdupq_n_u8(b' ');
        let tab = vdupq_n_u8(b'\t');
        let lf = vdupq_n_u8(b'\n');
        let ff = vdupq_n_u8(0x0C);
        let cr = vdupq_n_u8(b'\r');
        while i + 16 <= bytes.len() {
            let chunk = vld1q_u8(bytes.as_ptr().add(i));
            let ws = vorrq_u8(
                vorrq_u8(vceqq_u8(chunk, sp), vceqq_u8(chunk, tab)),
                vorrq_u8(
                    vorrq_u8(vceqq_u8(chunk, lf), vceqq_u8(chunk, ff)),
                    vceqq_u8(chunk, cr),
                ),
            );
            let stop = vmvnq_u8(ws);
            if vmaxvq_u8(stop) != 0 {
                return i + first_nonzero_lane_neon(stop);
            }
            i += 16;
        }
    }
    swar::skip_ascii_whitespace(bytes, i)
}

#[cfg(all(
    target_arch = "aarch64",
    target_endian = "little",
    target_feature = "neon"
))]
#[target_feature(enable = "neon")]
unsafe fn find_line_break_neon(bytes: &[u8], mut i: usize) -> usize {
    use core::arch::aarch64::{vceqq_u8, vdupq_n_u8, vld1q_u8, vmaxvq_u8, vorrq_u8};
    unsafe {
        let lf = vdupq_n_u8(b'\n');
        let cr = vdupq_n_u8(b'\r');
        while i + 16 <= bytes.len() {
            let chunk = vld1q_u8(bytes.as_ptr().add(i));
            let stop = vorrq_u8(vceqq_u8(chunk, lf), vceqq_u8(chunk, cr));
            if vmaxvq_u8(stop) != 0 {
                return i + first_nonzero_lane_neon(stop);
            }
            i += 16;
        }
    }
    swar::find_line_break(bytes, i)
}

#[cfg(all(
    target_arch = "aarch64",
    target_endian = "little",
    target_feature = "neon"
))]
#[target_feature(enable = "neon")]
unsafe fn scan_plain_string_neon(bytes: &[u8], mut i: usize, quote: u8) -> usize {
    use core::arch::aarch64::{vceqq_u8, vdupq_n_u8, vld1q_u8, vmaxvq_u8, vorrq_u8};
    unsafe {
        let q = vdupq_n_u8(quote);
        let bs = vdupq_n_u8(b'\\');
        let lf = vdupq_n_u8(b'\n');
        let cr = vdupq_n_u8(b'\r');
        while i + 16 <= bytes.len() {
            let chunk = vld1q_u8(bytes.as_ptr().add(i));
            let stop = vorrq_u8(
                vorrq_u8(vceqq_u8(chunk, q), vceqq_u8(chunk, bs)),
                vorrq_u8(vceqq_u8(chunk, lf), vceqq_u8(chunk, cr)),
            );
            if vmaxvq_u8(stop) != 0 {
                return i + first_nonzero_lane_neon(stop);
            }
            i += 16;
        }
    }
    swar::scan_plain_string(bytes, i, quote)
}

#[cfg(all(
    target_arch = "aarch64",
    target_endian = "little",
    target_feature = "neon"
))]
#[target_feature(enable = "neon")]
unsafe fn skip_ascii_ident_continue_neon(bytes: &[u8], mut i: usize) -> usize {
    use core::arch::aarch64::{
        vandq_u8, vceqq_u8, vcgeq_u8, vcleq_u8, vdupq_n_u8, vld1q_u8, vmaxvq_u8, vmvnq_u8, vorrq_u8,
    };
    unsafe {
        let d0 = vdupq_n_u8(b'0');
        let d9 = vdupq_n_u8(b'9');
        let ua = vdupq_n_u8(b'A');
        let uz = vdupq_n_u8(b'Z');
        let la = vdupq_n_u8(b'a');
        let lz = vdupq_n_u8(b'z');
        let us = vdupq_n_u8(b'_');
        while i + 16 <= bytes.len() {
            let chunk = vld1q_u8(bytes.as_ptr().add(i));
            let is_digit = vandq_u8(vcgeq_u8(chunk, d0), vcleq_u8(chunk, d9));
            let is_upper = vandq_u8(vcgeq_u8(chunk, ua), vcleq_u8(chunk, uz));
            let is_lower = vandq_u8(vcgeq_u8(chunk, la), vcleq_u8(chunk, lz));
            let is_ident = vorrq_u8(
                vorrq_u8(is_digit, is_upper),
                vorrq_u8(is_lower, vceqq_u8(chunk, us)),
            );
            let stop = vmvnq_u8(is_ident);
            if vmaxvq_u8(stop) != 0 {
                return i + first_nonzero_lane_neon(stop);
            }
            i += 16;
        }
    }
    swar::skip_ascii_ident_continue(bytes, i)
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn skip_ascii_whitespace_avx2(bytes: &[u8], mut i: usize) -> usize {
    use core::arch::x86_64::{
        __m256i, _mm256_cmpeq_epi8, _mm256_loadu_si256, _mm256_movemask_epi8, _mm256_or_si256,
        _mm256_set1_epi8,
    };
    unsafe {
        let sp = _mm256_set1_epi8(b' ' as i8);
        let tab = _mm256_set1_epi8(b'\t' as i8);
        let lf = _mm256_set1_epi8(b'\n' as i8);
        let ff = _mm256_set1_epi8(0x0C);
        let cr = _mm256_set1_epi8(b'\r' as i8);
        while i + 32 <= bytes.len() {
            let chunk = _mm256_loadu_si256(bytes.as_ptr().add(i).cast::<__m256i>());
            let ws = _mm256_or_si256(
                _mm256_or_si256(_mm256_cmpeq_epi8(chunk, sp), _mm256_cmpeq_epi8(chunk, tab)),
                _mm256_or_si256(
                    _mm256_or_si256(_mm256_cmpeq_epi8(chunk, lf), _mm256_cmpeq_epi8(chunk, ff)),
                    _mm256_cmpeq_epi8(chunk, cr),
                ),
            );
            let stop_mask = !(_mm256_movemask_epi8(ws) as u32);
            if stop_mask != 0 {
                return i + stop_mask.trailing_zeros() as usize;
            }
            i += 32;
        }
    }
    swar::skip_ascii_whitespace(bytes, i)
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn find_line_break_avx2(bytes: &[u8], mut i: usize) -> usize {
    use core::arch::x86_64::{
        __m256i, _mm256_cmpeq_epi8, _mm256_loadu_si256, _mm256_movemask_epi8, _mm256_or_si256,
        _mm256_set1_epi8,
    };
    unsafe {
        let lf = _mm256_set1_epi8(b'\n' as i8);
        let cr = _mm256_set1_epi8(b'\r' as i8);
        while i + 32 <= bytes.len() {
            let chunk = _mm256_loadu_si256(bytes.as_ptr().add(i).cast::<__m256i>());
            let stop = _mm256_or_si256(_mm256_cmpeq_epi8(chunk, lf), _mm256_cmpeq_epi8(chunk, cr));
            let mask = _mm256_movemask_epi8(stop) as u32;
            if mask != 0 {
                return i + mask.trailing_zeros() as usize;
            }
            i += 32;
        }
    }
    swar::find_line_break(bytes, i)
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn scan_plain_string_avx2(bytes: &[u8], mut i: usize, quote: u8) -> usize {
    use core::arch::x86_64::{
        __m256i, _mm256_cmpeq_epi8, _mm256_loadu_si256, _mm256_movemask_epi8, _mm256_or_si256,
        _mm256_set1_epi8,
    };
    unsafe {
        let q = _mm256_set1_epi8(quote as i8);
        let bs = _mm256_set1_epi8(b'\\' as i8);
        let lf = _mm256_set1_epi8(b'\n' as i8);
        let cr = _mm256_set1_epi8(b'\r' as i8);
        while i + 32 <= bytes.len() {
            let chunk = _mm256_loadu_si256(bytes.as_ptr().add(i).cast::<__m256i>());
            let stop = _mm256_or_si256(
                _mm256_or_si256(_mm256_cmpeq_epi8(chunk, q), _mm256_cmpeq_epi8(chunk, bs)),
                _mm256_or_si256(_mm256_cmpeq_epi8(chunk, lf), _mm256_cmpeq_epi8(chunk, cr)),
            );
            let mask = _mm256_movemask_epi8(stop) as u32;
            if mask != 0 {
                return i + mask.trailing_zeros() as usize;
            }
            i += 32;
        }
    }
    swar::scan_plain_string(bytes, i, quote)
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn skip_ascii_ident_continue_avx2(bytes: &[u8], mut i: usize) -> usize {
    use core::arch::x86_64::{
        __m256i, _mm256_andnot_si256, _mm256_cmpeq_epi8, _mm256_cmpgt_epi8, _mm256_loadu_si256,
        _mm256_movemask_epi8, _mm256_or_si256, _mm256_set1_epi8,
    };
    unsafe {
        let d_lo = _mm256_set1_epi8((b'0' - 1) as i8);
        let d_hi = _mm256_set1_epi8(b'9' as i8);
        let u_lo = _mm256_set1_epi8((b'A' - 1) as i8);
        let u_hi = _mm256_set1_epi8(b'Z' as i8);
        let l_lo = _mm256_set1_epi8((b'a' - 1) as i8);
        let l_hi = _mm256_set1_epi8(b'z' as i8);
        let us = _mm256_set1_epi8(b'_' as i8);
        while i + 32 <= bytes.len() {
            let chunk = _mm256_loadu_si256(bytes.as_ptr().add(i).cast::<__m256i>());
            let is_digit = _mm256_andnot_si256(
                _mm256_cmpgt_epi8(chunk, d_hi),
                _mm256_cmpgt_epi8(chunk, d_lo),
            );
            let is_upper = _mm256_andnot_si256(
                _mm256_cmpgt_epi8(chunk, u_hi),
                _mm256_cmpgt_epi8(chunk, u_lo),
            );
            let is_lower = _mm256_andnot_si256(
                _mm256_cmpgt_epi8(chunk, l_hi),
                _mm256_cmpgt_epi8(chunk, l_lo),
            );
            let is_ident = _mm256_or_si256(
                _mm256_or_si256(is_digit, is_upper),
                _mm256_or_si256(is_lower, _mm256_cmpeq_epi8(chunk, us)),
            );
            let stop_mask = !(_mm256_movemask_epi8(is_ident) as u32);
            if stop_mask != 0 {
                return i + stop_mask.trailing_zeros() as usize;
            }
            i += 32;
        }
    }
    swar::skip_ascii_ident_continue(bytes, i)
}

#[cfg(test)]
mod tests {
    use super::*;
    use themoretheless_tokenizer_core::scan as swar;

    #[test]
    fn simd_scanners_match_core_swar() {
        for len in 0..=128 {
            let spaces = vec![b' '; len];
            for offset in 0..=len {
                let mut buf = spaces.clone();
                buf.extend_from_slice(b"!\n\r");
                assert_eq!(
                    skip_ascii_whitespace(&buf, offset),
                    swar::skip_ascii_whitespace(&buf, offset)
                );
            }

            let ident = vec![b'a'; len];
            for offset in 0..=len {
                let mut buf = ident.clone();
                buf.extend_from_slice(b"-xyz");
                assert_eq!(
                    skip_ascii_ident_continue(&buf, offset),
                    swar::skip_ascii_ident_continue(&buf, offset)
                );
            }

            for term in [b'\n', b'\r'] {
                let mut buf = vec![b'x'; len];
                buf.push(term);
                buf.extend_from_slice(b"after");
                for offset in 0..=len {
                    assert_eq!(
                        find_line_break(&buf, offset),
                        swar::find_line_break(&buf, offset)
                    );
                }
            }

            for quote in [b'"', b'\''] {
                for term in [quote, b'\\', b'\n', b'\r'] {
                    let mut buf = vec![b's'; len];
                    buf.push(term);
                    buf.extend_from_slice(b"tail");
                    for offset in 0..=len {
                        assert_eq!(
                            scan_plain_string(&buf, offset, quote),
                            swar::scan_plain_string(&buf, offset, quote)
                        );
                    }
                }
            }
        }

        for b in 0u8..=255 {
            let mut ws = vec![b' '; 64];
            ws[33] = b;
            assert_eq!(
                skip_ascii_whitespace(&ws, 0),
                swar::skip_ascii_whitespace(&ws, 0)
            );
            let mut id = vec![b'Z'; 64];
            id[33] = b;
            assert_eq!(
                skip_ascii_ident_continue(&id, 0),
                swar::skip_ascii_ident_continue(&id, 0)
            );
            let mut lb = vec![b'A'; 64];
            lb[33] = b;
            assert_eq!(find_line_break(&lb, 0), swar::find_line_break(&lb, 0));
            let mut st = vec![b'Q'; 64];
            st[33] = b;
            assert_eq!(
                scan_plain_string(&st, 0, b'"'),
                swar::scan_plain_string(&st, 0, b'"')
            );
        }
    }
}
