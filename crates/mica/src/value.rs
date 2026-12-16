//! Concrete evaluated values and wire helpers for Mica.

use std::fmt;

/// A fully evaluated, concrete Mica value.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    /// Duration stored in nanoseconds.
    Duration(i64),
    /// Data size stored in bytes.
    Size(u64),
    /// Validated ISO-8601 date (`YYYY-MM-DD`) or datetime (`YYYY-MM-DDTHH:MM:SS(.frac)?(Z|[+-]HH:MM)`).
    Timestamp(String),
    /// Binary payload (`b64"..."` or `hex"..."`).
    Bytes(Vec<u8>),
    String(String),
    List(Vec<Value>),
    /// Order-preserving key-value object.
    Object(Vec<(String, Value)>),
}

impl Value {
    #[must_use]
    pub const fn type_name(&self) -> &'static str {
        match self {
            Self::Null => "null",
            Self::Bool(_) => "bool",
            Self::Int(_) => "int",
            Self::Float(_) => "float",
            Self::Duration(_) => "duration",
            Self::Size(_) => "size",
            Self::Timestamp(_) => "timestamp",
            Self::Bytes(_) => "bytes",
            Self::String(_) => "text",
            Self::List(_) => "list",
            Self::Object(_) => "object",
        }
    }

    #[must_use]
    pub const fn is_null(&self) -> bool {
        matches!(self, Self::Null)
    }

    #[must_use]
    pub const fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(b) => Some(*b),
            _ => None,
        }
    }

    #[must_use]
    pub const fn as_i64(&self) -> Option<i64> {
        match self {
            Self::Int(n) => Some(*n),
            _ => None,
        }
    }

    #[must_use]
    pub const fn as_f64(&self) -> Option<f64> {
        match self {
            Self::Float(f) => Some(*f),
            Self::Int(n) => Some(*n as f64),
            _ => None,
        }
    }

    #[must_use]
    pub const fn as_duration_nanos(&self) -> Option<i64> {
        match self {
            Self::Duration(n) => Some(*n),
            _ => None,
        }
    }

    #[must_use]
    pub const fn as_size_bytes(&self) -> Option<u64> {
        match self {
            Self::Size(b) => Some(*b),
            _ => None,
        }
    }

    #[must_use]
    pub fn as_timestamp(&self) -> Option<&str> {
        match self {
            Self::Timestamp(s) => Some(s.as_str()),
            _ => None,
        }
    }

    #[must_use]
    pub fn as_bytes(&self) -> Option<&[u8]> {
        match self {
            Self::Bytes(b) => Some(b.as_slice()),
            _ => None,
        }
    }

    #[must_use]
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(s) => Some(s.as_str()),
            _ => None,
        }
    }

    #[must_use]
    pub fn as_list(&self) -> Option<&[Value]> {
        match self {
            Self::List(xs) => Some(xs.as_slice()),
            _ => None,
        }
    }

    #[must_use]
    pub fn as_object(&self) -> Option<&[(String, Value)]> {
        match self {
            Self::Object(entries) => Some(entries.as_slice()),
            _ => None,
        }
    }

    #[must_use]
    pub fn get(&self, key: &str) -> Option<&Value> {
        let entries = self.as_object()?;
        entries.iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }

    /// Formats scalar values nicely for interpolation and `to_string`.
    #[must_use]
    pub fn display_string(&self) -> String {
        match self {
            Self::Null => "null".to_owned(),
            Self::Bool(b) => b.to_string(),
            Self::Int(n) => n.to_string(),
            Self::Float(f) => format_float(*f),
            Self::Duration(ns) => format_duration(*ns),
            Self::Size(bytes) => format_size(*bytes),
            Self::Timestamp(ts) => ts.clone(),
            Self::Bytes(b) => format!("b64\"{}\"", encode_base64(b)),
            Self::String(s) => s.clone(),
            Self::List(xs) => {
                let parts: Vec<String> = xs.iter().map(Self::repr_string).collect();
                format!("[{}]", parts.join(", "))
            }
            Self::Object(entries) => {
                let parts: Vec<String> = entries
                    .iter()
                    .map(|(k, v)| format!("{k}: {}", v.repr_string()))
                    .collect();
                format!("{{{}}}", parts.join(", "))
            }
        }
    }

    #[must_use]
    pub fn repr_string(&self) -> String {
        match self {
            Self::String(s) => format!("{s:?}"),
            other => other.display_string(),
        }
    }
}

impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.display_string())
    }
}

#[must_use]
pub fn format_float(f: f64) -> String {
    let val = if f == 0.0 { 0.0 } else { f };
    let s = val.to_string();
    if s.contains('.') || s.contains('e') || s.contains('E') {
        s
    } else {
        format!("{s}.0")
    }
}

#[must_use]
pub fn format_duration(nanos: i64) -> String {
    if nanos == 0 {
        return "0s".to_owned();
    }
    const UNITS: &[(&str, i64)] = &[
        ("d", 86_400_000_000_000),
        ("h", 3_600_000_000_000),
        ("m", 60_000_000_000),
        ("s", 1_000_000_000),
        ("ms", 1_000_000),
        ("us", 1_000),
        ("ns", 1),
    ];
    for &(unit, scale) in UNITS {
        if nanos % scale == 0 {
            return format!("{}{unit}", nanos / scale);
        }
    }
    let abs = nanos.unsigned_abs();
    for &(unit, scale) in UNITS {
        if abs >= scale as u64 {
            let val = nanos as f64 / scale as f64;
            return format!("{val}{unit}");
        }
    }
    format!("{nanos}ns")
}

#[must_use]
pub fn format_size(bytes: u64) -> String {
    if bytes == 0 {
        return "0B".to_owned();
    }
    const UNITS: &[(&str, u64)] = &[
        ("TiB", 1_099_511_627_776),
        ("GiB", 1_073_741_824),
        ("MiB", 1_048_576),
        ("KiB", 1024),
        ("TB", 1_000_000_000_000),
        ("GB", 1_000_000_000),
        ("MB", 1_000_000),
        ("KB", 1_000),
        ("B", 1),
    ];
    for &(unit, scale) in UNITS {
        if bytes.is_multiple_of(scale) {
            return format!("{}{unit}", bytes / scale);
        }
    }
    format!("{bytes}B")
}

/// Validates ISO-8601 date (`YYYY-MM-DD`) or datetime (`YYYY-MM-DD[T ]HH:MM:SS(.frac)?(Z|[+-]HH:MM)?`).
#[must_use]
pub fn validate_timestamp(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() < 10 {
        return false;
    }
    if !(b[0..4].iter().all(u8::is_ascii_digit)
        && b[4] == b'-'
        && b[5..7].iter().all(u8::is_ascii_digit)
        && b[7] == b'-'
        && b[8..10].iter().all(u8::is_ascii_digit))
    {
        return false;
    }
    let Ok(month) = s[5..7].parse::<u8>() else {
        return false;
    };
    let Ok(day) = s[8..10].parse::<u8>() else {
        return false;
    };
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return false;
    }
    if b.len() == 10 {
        return true;
    }
    if !matches!(b[10], b'T' | b't' | b' ') {
        return false;
    }
    if b.len() < 19 {
        return false;
    }
    if !(b[11..13].iter().all(u8::is_ascii_digit)
        && b[13] == b':'
        && b[14..16].iter().all(u8::is_ascii_digit)
        && b[16] == b':'
        && b[17..19].iter().all(u8::is_ascii_digit))
    {
        return false;
    }
    let Ok(hour) = s[11..13].parse::<u8>() else {
        return false;
    };
    let Ok(min) = s[14..16].parse::<u8>() else {
        return false;
    };
    let Ok(sec) = s[17..19].parse::<u8>() else {
        return false;
    };
    if hour > 23 || min > 59 || sec > 60 {
        return false;
    }
    let mut pos = 19;
    if pos < b.len() && b[pos] == b'.' {
        pos += 1;
        let frac_start = pos;
        while pos < b.len() && b[pos].is_ascii_digit() {
            pos += 1;
        }
        if pos == frac_start {
            return false;
        }
    }
    if pos == b.len() {
        return true;
    }
    if b[pos] == b'Z' || b[pos] == b'z' {
        return pos + 1 == b.len();
    }
    if matches!(b[pos], b'+' | b'-') {
        if pos + 6 != b.len() {
            return false;
        }
        if !(b[pos + 1..pos + 3].iter().all(u8::is_ascii_digit)
            && b[pos + 3] == b':'
            && b[pos + 4..pos + 6].iter().all(u8::is_ascii_digit))
        {
            return false;
        }
        let Ok(oh) = s[pos + 1..pos + 3].parse::<u8>() else {
            return false;
        };
        let Ok(om) = s[pos + 4..pos + 6].parse::<u8>() else {
            return false;
        };
        return oh <= 23 && om <= 59;
    }
    false
}

/// Encodes bytes using standard RFC 4648 base64 with `=` padding.
#[must_use]
pub fn encode_base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = u32::from(*chunk.get(1).unwrap_or(&0));
        let b2 = u32::from(*chunk.get(2).unwrap_or(&0));
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3F) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((triple >> 6) & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(triple & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

/// Decodes standard (or URL-safe) RFC 4648 base64, ignoring ASCII whitespace.
pub fn decode_base64(input: &str) -> Result<Vec<u8>, String> {
    let clean: Vec<u8> = input.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    if clean.is_empty() {
        return Ok(Vec::new());
    }
    if !clean.len().is_multiple_of(4) {
        return Err("base64 length must be a multiple of 4".to_owned());
    }
    let mut out = Vec::with_capacity((clean.len() / 4) * 3);
    for (idx, chunk) in clean.as_chunks::<4>().0.iter().enumerate() {
        let last_chunk = (idx + 1) * 4 == clean.len();
        let mut vals = [0u8; 4];
        let mut pad = 0usize;
        for (j, &b) in chunk.iter().enumerate() {
            if b == b'=' {
                if !last_chunk || j < 2 || (j == 2 && chunk[3] != b'=') {
                    return Err("misplaced `=` padding in base64".to_owned());
                }
                pad += 1;
                vals[j] = 0;
            } else if pad > 0 {
                return Err("non-padding character after `=` in base64".to_owned());
            } else {
                vals[j] = match b {
                    b'A'..=b'Z' => b - b'A',
                    b'a'..=b'z' => b - b'a' + 26,
                    b'0'..=b'9' => b - b'0' + 52,
                    b'+' | b'-' => 62,
                    b'/' | b'_' => 63,
                    _ => return Err(format!("invalid base64 byte `{}`", b as char)),
                };
            }
        }
        let triple = (u32::from(vals[0]) << 18)
            | (u32::from(vals[1]) << 12)
            | (u32::from(vals[2]) << 6)
            | u32::from(vals[3]);
        out.push(((triple >> 16) & 0xFF) as u8);
        if pad < 2 {
            out.push(((triple >> 8) & 0xFF) as u8);
        }
        if pad == 0 {
            out.push((triple & 0xFF) as u8);
        }
    }
    Ok(out)
}

/// Encodes bytes as lowercase hex.
#[must_use]
pub fn encode_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0xF) as usize] as char);
    }
    out
}

/// Decodes hex string, ignoring ASCII whitespace and underscores.
pub fn decode_hex(input: &str) -> Result<Vec<u8>, String> {
    let clean: Vec<u8> = input
        .bytes()
        .filter(|b| !b.is_ascii_whitespace() && *b != b'_')
        .collect();
    if !clean.len().is_multiple_of(2) {
        return Err("hex literal must have an even number of digits".to_owned());
    }
    let mut out = Vec::with_capacity(clean.len() / 2);
    for pair in clean.as_chunks::<2>().0 {
        let hi = hex_nibble(pair[0])?;
        let lo = hex_nibble(pair[1])?;
        out.push((hi << 4) | lo);
    }
    Ok(out)
}

fn hex_nibble(b: u8) -> Result<u8, String> {
    match b {
        b'0'..=b'9' => Ok(b - b'0'),
        b'a'..=b'f' => Ok(b - b'a' + 10),
        b'A'..=b'F' => Ok(b - b'A' + 10),
        _ => Err(format!("invalid hex digit `{}`", b as char)),
    }
}

/// Computes Levenshtein edit distance for helpful field typo diagnostics.
#[must_use]
pub fn levenshtein(a: &str, b: &str) -> usize {
    let a_chars: Vec<char> = a.chars().collect();
    let b_chars: Vec<char> = b.chars().collect();
    let m = a_chars.len();
    let n = b_chars.len();
    if m == 0 {
        return n;
    }
    if n == 0 {
        return m;
    }
    let mut prev: Vec<usize> = (0..=n).collect();
    let mut curr = vec![0; n + 1];
    for i in 1..=m {
        curr[0] = i;
        for j in 1..=n {
            let cost = usize::from(a_chars[i - 1] != b_chars[j - 1]);
            curr[j] = (prev[j] + 1).min(curr[j - 1] + 1).min(prev[j - 1] + cost);
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    prev[n]
}
