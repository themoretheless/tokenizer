//! Zero-allocation lexical scanning primitives shared across language and format engines.

/// Returns `true` when `text` is a non-empty ASCII integer with an optional leading `-`.
#[inline]
#[must_use]
pub fn is_ascii_integer(text: &str) -> bool {
    let digits = text.strip_prefix('-').unwrap_or(text);
    !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit())
}

/// Returns `true` when `text` is a non-integer ASCII decimal/float literal
/// (optional sign, digits with at least one `.` and/or an `e`/`E` exponent).
#[inline]
#[must_use]
pub fn is_ascii_decimal(text: &str) -> bool {
    let body = text.strip_prefix(['-', '+']).unwrap_or(text);
    let (mantissa, exponent) = match body.split_once(['e', 'E']) {
        Some((mantissa, exponent)) => (mantissa, Some(exponent)),
        None => (body, None),
    };
    let mantissa_ok = if let Some((head, tail)) = mantissa.split_once('.') {
        !tail.contains('.')
            && (head.is_empty() || head.bytes().all(|byte| byte.is_ascii_digit()))
            && (tail.is_empty() || tail.bytes().all(|byte| byte.is_ascii_digit()))
            && !(head.is_empty() && tail.is_empty())
    } else {
        !mantissa.is_empty() && mantissa.bytes().all(|byte| byte.is_ascii_digit())
    };
    if !mantissa_ok || !(mantissa.contains('.') || exponent.is_some()) {
        return false;
    }
    let Some(exponent) = exponent else {
        return true;
    };
    let digits = exponent.strip_prefix(['-', '+']).unwrap_or(exponent);
    !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit())
}

/// Fast first-byte dispatch for multi-character C-family / scripting operators.
#[inline]
#[must_use]
pub fn match_common_operator(bytes: &[u8], i: usize) -> Option<usize> {
    let b0 = *bytes.get(i)?;
    let b1 = *bytes.get(i + 1)?;
    match b0 {
        b'.' if b1 == b'.' && bytes.get(i + 2) == Some(&b'.') => Some(3),
        b'<' => match b1 {
            b'<' if bytes.get(i + 2) == Some(&b'=') => Some(3),
            b'<' | b'=' => Some(2),
            _ => None,
        },
        b'>' => match b1 {
            b'>' if bytes.get(i + 2) == Some(&b'=') => Some(3),
            b'>' | b'=' => Some(2),
            _ => None,
        },
        b'=' => match b1 {
            b'=' if bytes.get(i + 2) == Some(&b'=') => Some(3),
            b'=' | b'>' => Some(2),
            _ => None,
        },
        b'!' if b1 == b'=' => {
            if bytes.get(i + 2) == Some(&b'=') {
                Some(3)
            } else {
                Some(2)
            }
        }
        b'?' if b1 == b'?' => {
            if bytes.get(i + 2) == Some(&b'=') {
                Some(3)
            } else {
                Some(2)
            }
        }
        b'*' => match b1 {
            b'*' if bytes.get(i + 2) == Some(&b'=') => Some(3),
            b'*' | b'=' => Some(2),
            _ => None,
        },
        b'&' if matches!(b1, b'&' | b'=') => Some(2),
        b'|' if matches!(b1, b'|' | b'=') => Some(2),
        b'+' if matches!(b1, b'+' | b'=') => Some(2),
        b'-' if matches!(b1, b'-' | b'=' | b'>') => Some(2),
        b'/' | b'%' | b'^' if b1 == b'=' => Some(2),
        b':' if b1 == b':' => Some(2),
        _ => None,
    }
}

const SWAR_LO: u64 = 0x0101_0101_0101_0101;
const SWAR_HI: u64 = 0x8080_8080_8080_8080;

#[inline(always)]
const fn swar_eq_byte(word: u64, byte: u8) -> u64 {
    let x = word ^ (SWAR_LO * (byte as u64));
    !(((x & 0x7F7F_7F7F_7F7F_7F7F).wrapping_add(0x7F7F_7F7F_7F7F_7F7F)) | x) & SWAR_HI
}

#[inline(always)]
const fn swar_lt_byte(word: u64, limit: u8) -> u64 {
    word.wrapping_sub(SWAR_LO * limit as u64) & !word & SWAR_HI
}

#[inline(always)]
const fn swar_ascii_range(word: u64, lo: u8, hi: u8) -> u64 {
    let ascii = !word & SWAR_HI;
    let w = word & 0x7F7F_7F7F_7F7F_7F7F;
    let ge_lo = w.wrapping_add(SWAR_LO * (128 - lo as u64));
    let gt_hi = w.wrapping_add(SWAR_LO * (127 - hi as u64));
    ascii & ge_lo & !gt_hi & SWAR_HI
}

/// Advances `start` past contiguous ASCII whitespace (`' '`, `'\t'`, `'\n'`, `'\x0c'`, `'\r'`).
///
/// Uses safe 8-byte `u64` SWAR with a scalar tail.
#[inline]
#[must_use]
pub fn skip_ascii_whitespace(bytes: &[u8], mut i: usize) -> usize {
    while i + 8 <= bytes.len() {
        let word = u64::from_le_bytes(bytes[i..i + 8].try_into().unwrap());
        let ws = swar_eq_byte(word, b' ')
            | swar_eq_byte(word, b'\t')
            | swar_eq_byte(word, b'\n')
            | swar_eq_byte(word, 0x0C)
            | swar_eq_byte(word, b'\r');
        let stop = ws ^ SWAR_HI;
        if stop != 0 {
            return i + (stop.trailing_zeros() as usize >> 3);
        }
        i += 8;
    }
    skip_ascii_whitespace_scalar(bytes, i)
}

#[inline]
fn skip_ascii_whitespace_scalar(bytes: &[u8], mut i: usize) -> usize {
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    i
}

/// Returns the byte offset of the first `needle` byte at or after `i`, or `bytes.len()`.
#[inline]
#[must_use]
pub fn find_byte(bytes: &[u8], mut i: usize, needle: u8) -> usize {
    while i + 8 <= bytes.len() {
        let word = u64::from_le_bytes(bytes[i..i + 8].try_into().unwrap());
        let stop = swar_eq_byte(word, needle);
        if stop != 0 {
            return i + (stop.trailing_zeros() as usize >> 3);
        }
        i += 8;
    }
    find_byte_scalar(bytes, i, needle)
}

#[inline]
fn find_byte_scalar(bytes: &[u8], mut i: usize, needle: u8) -> usize {
    while i < bytes.len() && bytes[i] != needle {
        i += 1;
    }
    i
}

/// Returns the byte offset of the first `'\n'` or `'\r'` at or after `start`, or `bytes.len()`.
#[inline]
#[must_use]
pub fn find_line_break(bytes: &[u8], mut i: usize) -> usize {
    while i + 8 <= bytes.len() {
        let word = u64::from_le_bytes(bytes[i..i + 8].try_into().unwrap());
        let stop = swar_eq_byte(word, b'\n') | swar_eq_byte(word, b'\r');
        if stop != 0 {
            return i + (stop.trailing_zeros() as usize >> 3);
        }
        i += 8;
    }
    find_line_break_scalar(bytes, i)
}

#[inline]
fn find_line_break_scalar(bytes: &[u8], mut i: usize) -> usize {
    while i < bytes.len() {
        if matches!(bytes[i], b'\n' | b'\r') {
            return i;
        }
        i += 1;
    }
    i
}

/// Returns the byte offset of the first `quote`, `'\\'`, `'\n'`, or `'\r'` at or after `start`,
/// or `bytes.len()`.
#[inline]
#[must_use]
pub fn scan_plain_string(bytes: &[u8], mut i: usize, quote: u8) -> usize {
    while i + 8 <= bytes.len() {
        let word = u64::from_le_bytes(bytes[i..i + 8].try_into().unwrap());
        let stop = swar_eq_byte(word, quote)
            | swar_eq_byte(word, b'\\')
            | swar_eq_byte(word, b'\n')
            | swar_eq_byte(word, b'\r');
        if stop != 0 {
            return i + (stop.trailing_zeros() as usize >> 3);
        }
        i += 8;
    }
    scan_plain_string_scalar(bytes, i, quote)
}

#[inline]
fn scan_plain_string_scalar(bytes: &[u8], mut i: usize, quote: u8) -> usize {
    while i < bytes.len() {
        let b = bytes[i];
        if b == quote || b == b'\\' || b == b'\n' || b == b'\r' {
            return i;
        }
        i += 1;
    }
    i
}

/// Advances `start` past contiguous ASCII identifier continuation bytes (`[A-Za-z0-9_]`).
#[inline]
#[must_use]
pub fn skip_ascii_ident_continue(bytes: &[u8], mut i: usize) -> usize {
    while i + 8 <= bytes.len() {
        let word = u64::from_le_bytes(bytes[i..i + 8].try_into().unwrap());
        let is_ident = swar_ascii_range(word, b'0', b'9')
            | swar_ascii_range(word, b'A', b'Z')
            | swar_ascii_range(word, b'a', b'z')
            | swar_eq_byte(word, b'_');
        let stop = is_ident ^ SWAR_HI;
        if stop != 0 {
            return i + (stop.trailing_zeros() as usize >> 3);
        }
        i += 8;
    }
    skip_ascii_ident_continue_scalar(bytes, i)
}

#[inline]
fn skip_ascii_ident_continue_scalar(bytes: &[u8], mut i: usize) -> usize {
    while i < bytes.len() {
        let b = bytes[i];
        if !(b.is_ascii_alphanumeric() || b == b'_') {
            return i;
        }
        i += 1;
    }
    i
}

/// Advances `i` past contiguous occurrences of `byte`.
#[inline]
#[must_use]
pub fn skip_byte(bytes: &[u8], mut i: usize, byte: u8) -> usize {
    while i + 8 <= bytes.len() {
        let word = u64::from_le_bytes(bytes[i..i + 8].try_into().unwrap());
        let stop = swar_eq_byte(word, byte) ^ SWAR_HI;
        if stop != 0 {
            return i + (stop.trailing_zeros() as usize >> 3);
        }
        i += 8;
    }
    skip_byte_scalar(bytes, i, byte)
}

#[inline]
fn skip_byte_scalar(bytes: &[u8], mut i: usize, byte: u8) -> usize {
    while i < bytes.len() && bytes[i] == byte {
        i += 1;
    }
    i
}

/// Returns a SWAR-accelerated prefix length of `bytes` whose bytes are all
/// `>= 0x20` and `!= 0x7F` (safe for comment bodies); any trailing `< 8` bytes
/// remain for the caller's scalar tail.
#[inline]
#[must_use]
pub fn plain_printable_prefix(bytes: &[u8]) -> usize {
    let mut cursor = 0;
    while cursor + 8 <= bytes.len() {
        let word = u64::from_le_bytes(bytes[cursor..cursor + 8].try_into().unwrap());
        let stop = swar_lt_byte(word, 0x20) | swar_eq_byte(word, 0x7F);
        if stop != 0 {
            return cursor + (stop.trailing_zeros() >> 3) as usize;
        }
        cursor += 8;
    }
    cursor
}

/// Returns a SWAR-accelerated prefix length of `bytes` before any `'"'`,
/// `'\\'`, C0 control (`< 0x20`), or `0x7F`; any trailing `< 8` bytes remain for
/// the caller's scalar tail.
#[inline]
#[must_use]
pub fn plain_double_quoted_prefix(bytes: &[u8]) -> usize {
    let mut cursor = 0;
    while cursor + 8 <= bytes.len() {
        let word = u64::from_le_bytes(bytes[cursor..cursor + 8].try_into().unwrap());
        let stop = swar_eq_byte(word, b'"')
            | swar_eq_byte(word, b'\\')
            | swar_lt_byte(word, 0x20)
            | swar_eq_byte(word, 0x7F);
        if stop != 0 {
            return cursor + (stop.trailing_zeros() >> 3) as usize;
        }
        cursor += 8;
    }
    cursor
}

/// Returns a SWAR-accelerated prefix length of `bytes` before any `'\''`,
/// C0 control (`< 0x20`), or `0x7F`; any trailing `< 8` bytes remain for the
/// caller's scalar tail.
#[inline]
#[must_use]
pub fn plain_single_quoted_prefix(bytes: &[u8]) -> usize {
    let mut cursor = 0;
    while cursor + 8 <= bytes.len() {
        let word = u64::from_le_bytes(bytes[cursor..cursor + 8].try_into().unwrap());
        let stop = swar_eq_byte(word, b'\'') | swar_lt_byte(word, 0x20) | swar_eq_byte(word, 0x7F);
        if stop != 0 {
            return cursor + (stop.trailing_zeros() >> 3) as usize;
        }
        cursor += 8;
    }
    cursor
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_integers_and_decimals() {
        assert!(is_ascii_integer("0"));
        assert!(is_ascii_integer("-42"));
        assert!(!is_ascii_integer(""));
        assert!(!is_ascii_integer("-"));
        assert!(!is_ascii_integer("3.14"));

        assert!(is_ascii_decimal("3.14"));
        assert!(is_ascii_decimal("-0.5e+3"));
        assert!(is_ascii_decimal("1e5"));
        assert!(is_ascii_decimal(".5"));
        assert!(!is_ascii_decimal("."));
        assert!(!is_ascii_decimal("42"));
        assert!(!is_ascii_decimal("1.2.3"));
    }

    #[test]
    fn matches_all_multi_char_operators() {
        for op in [
            "...", "<<=", ">>=", "===", "!==", "??=", "**=", "<<", ">>", "<=", ">=", "==", "!=",
            "&&", "||", "**", "+=", "-=", "*=", "/=", "%=", "&=", "|=", "^=", "->", "=>", "::",
            "++", "--", "??",
        ] {
            assert_eq!(
                match_common_operator(op.as_bytes(), 0),
                Some(op.len()),
                "failed on {op}"
            );
        }
        assert_eq!(match_common_operator(b"+", 0), None);
        assert_eq!(match_common_operator(b"..x", 0), None);
    }

    #[test]
    fn simd_scanners_match_scalar_reference() {
        let mut corpus = Vec::new();
        for b in 0u8..=255 {
            corpus.push(b);
        }
        // Long runs of whitespace, identifiers, comments, and strings across 0..=128 boundaries.
        for len in 0..=128 {
            let spaces = vec![b' '; len];
            for offset in 0..=len {
                let mut buf = spaces.clone();
                buf.extend_from_slice(b"!\n\r");
                assert_eq!(
                    skip_ascii_whitespace(&buf, offset),
                    skip_ascii_whitespace_scalar(&buf, offset),
                    "whitespace mismatch len={len} offset={offset}"
                );
            }

            let ident = vec![b'a'; len];
            for offset in 0..=len {
                let mut buf = ident.clone();
                buf.extend_from_slice(b"-xyz");
                assert_eq!(
                    skip_ascii_ident_continue(&buf, offset),
                    skip_ascii_ident_continue_scalar(&buf, offset),
                    "ident mismatch len={len} offset={offset}"
                );
            }

            let comment = vec![b'x'; len];
            for term in *b"\n\r" {
                let mut buf = comment.clone();
                buf.push(term);
                buf.extend_from_slice(b"after");
                for offset in 0..=len {
                    assert_eq!(
                        find_line_break(&buf, offset),
                        find_line_break_scalar(&buf, offset),
                        "line break mismatch len={len} offset={offset}"
                    );
                }
            }

            for offset in 0..=len {
                let mut buf = comment.clone();
                buf.push(b'<');
                buf.extend_from_slice(b"after");
                assert_eq!(
                    find_byte(&buf, offset, b'<'),
                    find_byte_scalar(&buf, offset, b'<'),
                    "find_byte mismatch len={len} offset={offset}"
                );
            }

            for quote in *b"\"'" {
                for term in [quote, b'\\', b'\n', b'\r'] {
                    let mut buf = vec![b's'; len];
                    buf.push(term);
                    buf.extend_from_slice(b"tail");
                    for offset in 0..=len {
                        assert_eq!(
                            scan_plain_string(&buf, offset, quote),
                            scan_plain_string_scalar(&buf, offset, quote),
                            "plain string mismatch len={len} offset={offset} term={term}"
                        );
                    }
                }
            }
        }

        // Verify all 256 byte values individually at every offset in a 64-byte window.
        for b in corpus {
            let mut buf = vec![b' '; 64];
            buf[33] = b;
            assert_eq!(
                skip_ascii_whitespace(&buf, 0),
                skip_ascii_whitespace_scalar(&buf, 0),
                "byte {b:#04x}"
            );
            let mut ibuf = vec![b'Z'; 64];
            ibuf[33] = b;
            assert_eq!(
                skip_ascii_ident_continue(&ibuf, 0),
                skip_ascii_ident_continue_scalar(&ibuf, 0),
                "ident byte {b:#04x}"
            );
            let mut lbuf = vec![b'A'; 64];
            lbuf[33] = b;
            assert_eq!(
                find_line_break(&lbuf, 0),
                find_line_break_scalar(&lbuf, 0),
                "linebreak byte {b:#04x}"
            );
            let mut sbuf = vec![b'Q'; 64];
            sbuf[33] = b;
            assert_eq!(
                scan_plain_string(&sbuf, 0, b'"'),
                scan_plain_string_scalar(&sbuf, 0, b'"'),
                "string byte {b:#04x}"
            );
            let mut bbuf = vec![b'x'; 64];
            bbuf[33] = b;
            assert_eq!(
                find_byte(&bbuf, 0, b),
                find_byte_scalar(&bbuf, 0, b),
                "find_byte {b:#04x}"
            );
        }

        // Verify control byte 0x0B (\v) is NOT skipped as ascii whitespace.
        let vtab = b"   \x0B   ";
        assert_eq!(skip_ascii_whitespace(vtab, 0), 3);
        assert_eq!(skip_ascii_whitespace_scalar(vtab, 0), 3);

        // Verify skip_byte, plain_printable_prefix, plain_double_quoted_prefix, and
        // plain_single_quoted_prefix match scalar references across lengths and bytes.
        let printable_scalar = |bytes: &[u8]| -> usize {
            bytes
                .iter()
                .position(|&b| b < 0x20 || b == 0x7F)
                .unwrap_or(bytes.len())
        };
        let dq_scalar = |bytes: &[u8]| -> usize {
            bytes
                .iter()
                .position(|&b| b == b'"' || b == b'\\' || b < 0x20 || b == 0x7F)
                .unwrap_or(bytes.len())
        };
        let sq_scalar = |bytes: &[u8]| -> usize {
            bytes
                .iter()
                .position(|&b| b == b'\'' || b < 0x20 || b == 0x7F)
                .unwrap_or(bytes.len())
        };

        for len in 0..=128 {
            let mut sp = vec![b' '; len];
            sp.push(b'x');
            for offset in 0..=len {
                assert_eq!(
                    skip_byte(&sp, offset, b' '),
                    skip_byte_scalar(&sp, offset, b' '),
                    "skip_byte mismatch len={len} offset={offset}"
                );
            }
            for b in 0u8..=255 {
                let mut buf = vec![b'a'; len];
                buf.push(b);
                buf.extend_from_slice(b"tail");
                let p = plain_printable_prefix(&buf);
                let sp_idx = printable_scalar(&buf);
                assert!(p <= sp_idx);
                if p < buf.len().saturating_sub(7) {
                    assert_eq!(p, sp_idx, "printable prefix len={len} b={b:#04x}");
                }

                let dq = plain_double_quoted_prefix(&buf);
                let sdq_idx = dq_scalar(&buf);
                assert!(dq <= sdq_idx);
                if dq < buf.len().saturating_sub(7) {
                    assert_eq!(dq, sdq_idx, "dq prefix len={len} b={b:#04x}");
                }

                let sq = plain_single_quoted_prefix(&buf);
                let ssq_idx = sq_scalar(&buf);
                assert!(sq <= ssq_idx);
                if sq < buf.len().saturating_sub(7) {
                    assert_eq!(sq, ssq_idx, "sq prefix len={len} b={b:#04x}");
                }
            }
        }
    }
}
