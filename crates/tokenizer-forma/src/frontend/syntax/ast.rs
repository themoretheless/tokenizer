//! Transport AST helpers, pure-function table, and UTF-16 expression span tables.

use serde_json::{Value as V, json};

pub(super) fn empty_node(kind: &str, start: usize) -> V {
    json!({"type":kind,"start":start,"props":{},"propertyRanges":{},"statementRanges":{},"bindings":{},"events":{},"children":[],"slots":{},"matches":[],"forward":[]})
}
pub(super) fn object() -> V {
    json!({})
}
pub(super) fn array() -> V {
    json!([])
}
pub(super) fn push(v: &mut V, key: &str, item: V) {
    v[key].as_array_mut().unwrap().push(item)
}
pub(super) fn has(v: &V, key: &str) -> bool {
    v.as_object().is_some_and(|o| o.contains_key(key))
}
pub(super) fn nonempty(v: &V) -> bool {
    v.as_array().is_some_and(|a| !a.is_empty()) || v.as_object().is_some_and(|o| !o.is_empty())
}
#[inline]
pub(super) fn name(s: &str) -> bool {
    let [first, rest @ ..] = s.as_bytes() else {
        return false;
    };
    (first.is_ascii_alphabetic() || *first == b'_')
        && rest.iter().all(|b| b.is_ascii_alphanumeric() || *b == b'_')
}
#[inline]
pub(super) fn path(s: &str) -> bool {
    let bytes = s.as_bytes();
    if bytes.is_empty() {
        return false;
    }
    let mut expect_start = true;
    for &b in bytes {
        if expect_start {
            if !(b.is_ascii_alphabetic() || b == b'_') {
                return false;
            }
            expect_start = false;
        } else if b == b'.' {
            expect_start = true;
        } else if !(b.is_ascii_alphanumeric() || b == b'_') {
            return false;
        }
    }
    !expect_start
}
#[inline]
pub(crate) fn is_pure_function(s: &str) -> bool {
    crate::builtins::lookup_pure_function(s).is_some()
}
#[derive(Debug, Clone)]
pub(crate) struct SpanRoot {
    pub prefix_ends: Vec<usize>,
    pub value: V,
    pub from: usize,
    pub to: usize,
}

#[derive(Debug)]
pub(crate) struct ExpressionSpan<'a> {
    pub value: &'a V,
    pub binary_depth: usize,
    pub from: usize,
    pub to: usize,
}

#[derive(Debug, Default)]
pub(crate) struct SpanTable<'a> {
    pub entries: Vec<ExpressionSpan<'a>>,
}

impl<'a> SpanTable<'a> {
    // Equal expressions must have equally long left binary chains, even
    // after identifier resolution. Use this only to reject mismatches.
    pub fn binary_depth(mut value: &V) -> usize {
        let mut depth = 0;
        while value["expression"]["kind"].as_str() == Some("binary") {
            value = &value["expression"]["left"];
            depth += 1;
        }
        depth
    }

    /// Each precedence loop retains its final AST once. Earlier left operands
    /// are nested inside it, so recording one end offset per prefix suffices.
    pub fn new(roots: &'a [SpanRoot]) -> Self {
        let mut entries = Vec::with_capacity(roots.len());
        for root in roots {
            let mut value = &root.value;
            let from = root.from;
            let start = entries.len();
            let mut binary_depth = Self::binary_depth(value);
            entries.push(ExpressionSpan {
                value,
                binary_depth,
                from,
                to: root.to,
            });
            for &to in root.prefix_ends.iter().rev() {
                let expr = &value["expression"];
                let next = match expr["kind"].as_str() {
                    Some("binary") => &expr["left"],
                    Some("conditional") => &expr["condition"],
                    Some("member") => &expr["object"],
                    Some("call") => &expr["args"][0],
                    // The parser records one prefix end per node it wraps, so a
                    // missing node means an invariant broke. Drop the remaining
                    // spans instead of aborting a host process on user input.
                    _ => {
                        debug_assert!(false, "unexpected prefix expression");
                        break;
                    }
                };
                value = next;
                binary_depth = if binary_depth > 0 {
                    binary_depth - 1
                } else {
                    Self::binary_depth(value)
                };
                entries.push(ExpressionSpan {
                    value,
                    binary_depth,
                    from,
                    to,
                });
            }
            // Dotted members can share an end offset. Preserve insertion order.
            entries[start..].reverse();
        }
        entries.sort_by_key(|e| (e.from, e.to));
        Self { entries }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entries(source: &str) -> Vec<(usize, usize, usize)> {
        let (_, roots) = crate::frontend::syntax::parser::parse_with_span_table(source).unwrap();
        SpanTable::new(&roots)
            .entries
            .into_iter()
            .map(|entry| (entry.from, entry.to, entry.binary_depth))
            .collect()
    }

    fn chain_from(source: &str, needle: &str) -> Vec<(usize, usize, usize)> {
        let base = source.find(needle).unwrap();
        entries(source)
            .into_iter()
            .filter(|entry| entry.0 >= base)
            .collect()
    }

    #[test]
    fn prefix_spans_cover_each_left_operand_once_in_document_order() {
        // The precedence loop keeps only the final AST and one end offset per
        // prefix, so `x + x + 1` must expand to depths 2, 1 and 0.
        let source = "component A { state x: Number = 1; Text { width: x + x + 1; } }";
        let base = source.find("x + x + 1").unwrap();
        assert_eq!(
            chain_from(source, "x + x + 1"),
            vec![
                (base, base + 1, 0),
                (base, base + 5, 1),
                (base, base + 9, 2),
                (base + 4, base + 5, 0),
                (base + 8, base + 9, 0),
            ]
        );
    }

    #[test]
    fn a_prefix_walk_stops_at_a_call_receiver() {
        // `len(...)` is a call node, so its prefix must descend through args[0]
        // and still land on the receiver's own span.
        let source =
            "component A { state a: Number = 1; Text { width: len(state.a.b) + state.a.b; } }";
        let base = source.find("len(").unwrap();
        assert_eq!(
            chain_from(source, "len("),
            vec![
                (base, base + 14, 0),
                (base, base + 26, 1),
                (base + 4, base + 13, 0),
                (base + 17, base + 26, 0),
            ]
        );
    }
}
