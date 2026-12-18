//! Borrowing, order-preserving JSON value types.

use std::{borrow::Cow, error::Error, fmt};

use themoretheless_tokenizer_core::Span;

/// The broad category of a parsed JSON value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ValueKind {
    Object,
    Array,
    String,
    Number,
    Boolean,
    Null,
}

/// A parsed JSON value borrowing raw strings and numbers from its source.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum Value<'source> {
    Object(Object<'source>),
    Array(Array<'source>),
    String(StringValue<'source>),
    Number(Number<'source>),
    Boolean(Boolean),
    Null(Null),
}

impl<'source> Value<'source> {
    #[must_use]
    pub const fn kind(&self) -> ValueKind {
        match self {
            Self::Object(_) => ValueKind::Object,
            Self::Array(_) => ValueKind::Array,
            Self::String(_) => ValueKind::String,
            Self::Number(_) => ValueKind::Number,
            Self::Boolean(_) => ValueKind::Boolean,
            Self::Null(_) => ValueKind::Null,
        }
    }

    #[must_use]
    pub const fn span(&self) -> Span {
        match self {
            Self::Object(value) => value.span,
            Self::Array(value) => value.span,
            Self::String(value) => value.span(),
            Self::Number(value) => value.span(),
            Self::Boolean(value) => value.span,
            Self::Null(value) => value.span,
        }
    }

    #[must_use]
    pub const fn as_object(&self) -> Option<&Object<'source>> {
        if let Self::Object(value) = self {
            Some(value)
        } else {
            None
        }
    }

    #[must_use]
    pub const fn as_array(&self) -> Option<&Array<'source>> {
        if let Self::Array(value) = self {
            Some(value)
        } else {
            None
        }
    }

    #[must_use]
    pub fn as_str(&self) -> Option<&str> {
        if let Self::String(value) = self {
            value.decoded()
        } else {
            None
        }
    }

    #[must_use]
    pub const fn as_number(&self) -> Option<&Number<'source>> {
        if let Self::Number(value) = self {
            Some(value)
        } else {
            None
        }
    }

    #[must_use]
    pub const fn as_bool(&self) -> Option<bool> {
        if let Self::Boolean(value) = self {
            Some(value.value)
        } else {
            None
        }
    }

    #[must_use]
    pub const fn is_null(&self) -> bool {
        matches!(self, Self::Null(_))
    }
}

/// An object that preserves member order and duplicate keys.
#[derive(Debug, Clone, PartialEq)]
pub struct Object<'source> {
    members: Vec<Member<'source>>,
    span: Span,
}

impl<'source> Object<'source> {
    pub(crate) fn new(members: Vec<Member<'source>>, span: Span) -> Self {
        Self { members, span }
    }

    #[must_use]
    pub fn members(&self) -> &[Member<'source>] {
        &self.members
    }

    #[must_use]
    pub const fn span(&self) -> Span {
        self.span
    }

    #[must_use]
    pub fn get(&self, key: &str) -> Option<&Value<'source>> {
        self.members
            .iter()
            .find(|member| member.key.decoded() == Some(key))
            .map(|member| &member.value)
    }

    pub fn get_all<'object, 'key>(
        &'object self,
        key: &'key str,
    ) -> impl Iterator<Item = &'object Value<'source>> + use<'object, 'key, 'source> {
        self.members
            .iter()
            .filter(move |member| member.key.decoded() == Some(key))
            .map(|member| &member.value)
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.members.is_empty()
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.members.len()
    }
}

/// One object property and value.
///
/// The member span follows from the key start and the value end, so it is not
/// stored a second time.
#[derive(Clone, PartialEq)]
pub struct Member<'source> {
    key: StringValue<'source>,
    value: Value<'source>,
}

impl<'source> Member<'source> {
    pub(crate) fn new(key: StringValue<'source>, value: Value<'source>) -> Self {
        Self { key, value }
    }

    #[must_use]
    pub const fn key(&self) -> &StringValue<'source> {
        &self.key
    }

    #[must_use]
    pub const fn value(&self) -> &Value<'source> {
        &self.value
    }

    #[must_use]
    pub const fn span(&self) -> Span {
        Span::new(self.key.span().start, self.value.span().end)
    }
}

impl fmt::Debug for Member<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Member")
            .field("key", &self.key)
            .field("value", &self.value)
            .field("span", &self.span())
            .finish()
    }
}

/// A JSON array.
#[derive(Debug, Clone, PartialEq)]
pub struct Array<'source> {
    elements: Vec<Value<'source>>,
    span: Span,
}

impl<'source> Array<'source> {
    pub(crate) fn new(elements: Vec<Value<'source>>, span: Span) -> Self {
        Self { elements, span }
    }

    #[must_use]
    pub fn elements(&self) -> &[Value<'source>] {
        &self.elements
    }

    #[must_use]
    pub const fn span(&self) -> Span {
        self.span
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.elements.is_empty()
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.elements.len()
    }
}

#[derive(Clone)]
enum DecodedString {
    Unescaped,
    Invalid,
    Owned(String),
}

/// A raw and, when valid, decoded JSON string.
///
/// `raw` includes the surrounding quotes. `value` is `None` for malformed
/// strings, allowing recovery parses without presenting corrupt text as valid.
#[derive(Clone)]
pub struct StringValue<'source> {
    raw: &'source str,
    value: DecodedString,
    /// Byte offset of `raw` in the source; its end follows from the raw text.
    start: usize,
}

impl PartialEq for StringValue<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.raw == other.raw && self.start == other.start && self.decoded() == other.decoded()
    }
}

impl Eq for StringValue<'_> {}

impl<'source> StringValue<'source> {
    #[inline]
    pub(crate) const fn new_unescaped(raw: &'source str, start: usize) -> Self {
        Self {
            raw,
            value: DecodedString::Unescaped,
            start,
        }
    }

    #[inline]
    pub(crate) const fn new_invalid(raw: &'source str, start: usize) -> Self {
        Self {
            raw,
            value: DecodedString::Invalid,
            start,
        }
    }

    #[inline]
    pub(crate) const fn new_owned(raw: &'source str, value: String, start: usize) -> Self {
        Self {
            raw,
            value: DecodedString::Owned(value),
            start,
        }
    }

    #[must_use]
    pub const fn raw(&self) -> &'source str {
        self.raw
    }

    #[must_use]
    pub const fn span(&self) -> Span {
        Span::new(self.start, self.start + self.raw.len())
    }

    #[must_use]
    pub fn decoded(&self) -> Option<&str> {
        match &self.value {
            DecodedString::Unescaped => Some(&self.raw[1..self.raw.len() - 1]),
            DecodedString::Invalid => None,
            DecodedString::Owned(value) => Some(value),
        }
    }

    #[must_use]
    pub const fn is_valid(&self) -> bool {
        !matches!(self.value, DecodedString::Invalid)
    }

    #[must_use]
    pub fn into_decoded(self) -> Option<Cow<'source, str>> {
        match self.value {
            DecodedString::Unescaped => Some(Cow::Borrowed(&self.raw[1..self.raw.len() - 1])),
            DecodedString::Invalid => None,
            DecodedString::Owned(value) => Some(Cow::Owned(value)),
        }
    }
}

impl fmt::Debug for StringValue<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("StringValue")
            .field("raw", &self.raw())
            .field("value", &self.decoded())
            .field("span", &self.span())
            .finish()
    }
}

/// A lossless JSON number. Conversion is explicit, so parsing never silently
/// rounds large integers through `f64`.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Number<'source> {
    raw: &'source str,
    /// Byte offset of `raw` in the source; its end follows from the raw text.
    start: usize,
    valid: bool,
}

impl<'source> Number<'source> {
    pub(crate) const fn new(raw: &'source str, start: usize, valid: bool) -> Self {
        Self { raw, start, valid }
    }

    #[must_use]
    pub const fn as_str(self) -> &'source str {
        self.raw
    }

    #[must_use]
    pub const fn span(self) -> Span {
        Span::new(self.start, self.start + self.raw.len())
    }

    #[must_use]
    pub const fn is_valid(self) -> bool {
        self.valid
    }

    pub fn as_i64(self) -> Result<i64, NumberError> {
        if !self.valid {
            return Err(NumberError::InvalidJsonNumber);
        }
        if self
            .raw
            .bytes()
            .any(|byte| matches!(byte, b'.' | b'e' | b'E'))
        {
            return Err(NumberError::NotInteger);
        }
        self.raw.parse().map_err(|_| NumberError::OutOfRange)
    }

    pub fn as_u64(self) -> Result<u64, NumberError> {
        if !self.valid {
            return Err(NumberError::InvalidJsonNumber);
        }
        if self.raw.starts_with('-') {
            return Err(NumberError::NegativeUnsigned);
        }
        if self
            .raw
            .bytes()
            .any(|byte| matches!(byte, b'.' | b'e' | b'E'))
        {
            return Err(NumberError::NotInteger);
        }
        self.raw.parse().map_err(|_| NumberError::OutOfRange)
    }

    pub fn as_f64(self) -> Result<f64, NumberError> {
        if !self.valid {
            return Err(NumberError::InvalidJsonNumber);
        }
        let value: f64 = self.raw.parse().map_err(|_| NumberError::InvalidFloat)?;
        if value.is_finite() {
            // A zero exponent or zero fractional digits are still exactly zero:
            // only a non-zero mantissa can underflow to zero.
            let mantissa = self
                .raw
                .trim_start_matches('-')
                .split(['e', 'E'])
                .next()
                .unwrap_or(self.raw);
            if value == 0.0 && mantissa.bytes().any(|byte| matches!(byte, b'1'..=b'9')) {
                Err(NumberError::Underflow)
            } else {
                Ok(value)
            }
        } else {
            Err(NumberError::NonFinite)
        }
    }
}

/// A number conversion failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum NumberError {
    InvalidJsonNumber,
    NotInteger,
    NegativeUnsigned,
    OutOfRange,
    InvalidFloat,
    NonFinite,
    Underflow,
}

impl fmt::Display for NumberError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::InvalidJsonNumber => "the token is not a valid JSON number",
            Self::NotInteger => "the JSON number spelling is not an integer",
            Self::NegativeUnsigned => "a negative JSON number cannot be converted to u64",
            Self::OutOfRange => "the JSON integer is outside the requested type's range",
            Self::InvalidFloat => "the JSON number cannot be represented as an f64",
            Self::NonFinite => "the JSON number overflows to a non-finite f64",
            Self::Underflow => "the JSON number underflows to zero as an f64",
        })
    }
}

impl Error for NumberError {}

impl fmt::Debug for Number<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Number")
            .field("raw", &self.raw)
            .field("span", &self.span())
            .field("valid", &self.valid)
            .finish()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Boolean {
    value: bool,
    span: Span,
}

impl Boolean {
    pub(crate) const fn new(value: bool, span: Span) -> Self {
        Self { value, span }
    }

    #[must_use]
    pub const fn value(self) -> bool {
        self.value
    }

    #[must_use]
    pub const fn span(self) -> Span {
        self.span
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Null {
    span: Span,
}

impl Null {
    pub(crate) const fn new(span: Span) -> Self {
        Self { span }
    }

    #[must_use]
    pub const fn span(self) -> Span {
        self.span
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn number_conversions_are_explicit_and_checked() {
        let integer = Number {
            raw: "42",
            start: 0,
            valid: true,
        };
        assert_eq!(integer.as_i64(), Ok(42));
        assert_eq!(integer.as_u64(), Ok(42));
        assert_eq!(integer.as_f64(), Ok(42.0));

        let huge = Number {
            raw: "1e9999",
            start: 0,
            valid: true,
        };
        assert_eq!(huge.as_f64(), Err(NumberError::NonFinite));

        let tiny = Number {
            raw: "1e-9999",
            start: 0,
            valid: true,
        };
        assert_eq!(tiny.as_f64(), Err(NumberError::Underflow));

        for raw in ["0e5", "0.0e9999", "0.000e-999", "-0.0e5"] {
            let exact_zero = Number {
                raw,
                start: 0,
                valid: true,
            };
            assert_eq!(exact_zero.as_f64(), Ok(0.0), "{raw}");
        }

        let decimal = Number {
            raw: "1.0",
            start: 0,
            valid: true,
        };
        assert_eq!(decimal.as_i64(), Err(NumberError::NotInteger));
    }

    #[test]
    fn objects_preserve_and_expose_duplicate_keys() {
        let key = |raw| StringValue::new_unescaped(raw, 0);
        let value = |value| {
            Value::Boolean(Boolean {
                value,
                span: Span::new(0, 1),
            })
        };
        let object = Object {
            members: vec![
                Member {
                    key: key("\"x\""),
                    value: value(true),
                },
                Member {
                    key: key("\"x\""),
                    value: value(false),
                },
            ],
            span: Span::new(0, 1),
        };
        assert_eq!(object.get_all("x").count(), 2);
        assert_eq!(object.get("x").and_then(Value::as_bool), Some(true));
    }

    #[test]
    fn compact_ast_node_sizes() {
        assert!(size_of::<StringValue<'_>>() <= 48);
        assert!(size_of::<Value<'_>>() <= 48);
        assert!(size_of::<Member<'_>>() <= 96);
    }
}
