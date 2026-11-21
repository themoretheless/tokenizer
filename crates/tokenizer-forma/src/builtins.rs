//! Single authoritative signature catalog for built-in Forma pure functions.
//!
//! Shared across the frontend parser (`is_pure_function`), static expression
//! typechecker (`pure_function_arity` / `infer_call`), and runtime evaluator.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PureFunctionSpec {
    pub name: &'static str,
    pub min_arity: usize,
    pub max_arity: Option<usize>,
    pub arity_label: &'static str,
}

impl PureFunctionSpec {
    #[inline]
    pub(crate) const fn exact(name: &'static str, arity: usize, arity_label: &'static str) -> Self {
        Self {
            name,
            min_arity: arity,
            max_arity: Some(arity),
            arity_label,
        }
    }

    #[inline]
    pub(crate) const fn range(
        name: &'static str,
        min_arity: usize,
        max_arity: usize,
        arity_label: &'static str,
    ) -> Self {
        Self {
            name,
            min_arity,
            max_arity: Some(max_arity),
            arity_label,
        }
    }

    #[inline]
    pub(crate) const fn variadic(
        name: &'static str,
        min_arity: usize,
        arity_label: &'static str,
    ) -> Self {
        Self {
            name,
            min_arity,
            max_arity: None,
            arity_label,
        }
    }

    #[inline]
    pub(crate) fn accepts_arity(&self, count: usize) -> bool {
        count >= self.min_arity && self.max_arity.is_none_or(|max| count <= max)
    }
}

/// Lexicographically sorted catalog of all built-in pure Forma functions.
pub(crate) const PURE_FUNCTIONS: &[PureFunctionSpec] = &[
    PureFunctionSpec::exact("Bool", 1, "1"),
    PureFunctionSpec::exact("Number", 1, "1"),
    PureFunctionSpec::exact("String", 1, "1"),
    PureFunctionSpec::exact("abs", 1, "1"),
    PureFunctionSpec::exact("all", 1, "1"),
    PureFunctionSpec::exact("alpha", 2, "2"),
    PureFunctionSpec::exact("any", 1, "1"),
    PureFunctionSpec::exact("avg", 1, "1"),
    PureFunctionSpec::exact("capitalize", 1, "1"),
    PureFunctionSpec::exact("ceil", 1, "1"),
    PureFunctionSpec::exact("chunk", 2, "2"),
    PureFunctionSpec::exact("clamp", 3, "3"),
    PureFunctionSpec::variadic("coalesce", 1, ">= 1"),
    PureFunctionSpec::exact("compact", 1, "1"),
    PureFunctionSpec::exact("contains", 2, "2"),
    PureFunctionSpec::exact("contrast", 2, "2"),
    PureFunctionSpec::exact("count", 1, "1"),
    PureFunctionSpec::exact("darken", 2, "2"),
    PureFunctionSpec::exact("desaturate", 2, "2"),
    PureFunctionSpec::exact("endsWith", 2, "2"),
    PureFunctionSpec::exact("entries", 1, "1"),
    PureFunctionSpec::exact("find", 3, "3"),
    PureFunctionSpec::exact("first", 1, "1"),
    PureFunctionSpec::exact("flatten", 1, "1"),
    PureFunctionSpec::exact("floor", 1, "1"),
    PureFunctionSpec::range("formatNumber", 1, 2, "1..=2"),
    PureFunctionSpec::exact("fromEntries", 1, "1"),
    PureFunctionSpec::exact("groupBy", 2, "2"),
    PureFunctionSpec::exact("includes", 2, "2"),
    PureFunctionSpec::exact("indexOf", 2, "2"),
    PureFunctionSpec::exact("invert", 1, "1"),
    PureFunctionSpec::exact("isEmpty", 1, "1"),
    PureFunctionSpec::range("isValid", 2, 3, "2..=3"),
    PureFunctionSpec::range("join", 1, 2, "1..=2"),
    PureFunctionSpec::exact("keys", 1, "1"),
    PureFunctionSpec::exact("last", 1, "1"),
    PureFunctionSpec::exact("len", 1, "1"),
    PureFunctionSpec::exact("lerp", 3, "3"),
    PureFunctionSpec::exact("lighten", 2, "2"),
    PureFunctionSpec::exact("lower", 1, "1"),
    PureFunctionSpec::variadic("max", 1, ">= 1"),
    PureFunctionSpec::variadic("merge", 2, ">= 2"),
    PureFunctionSpec::variadic("min", 1, ">= 1"),
    PureFunctionSpec::range("mix", 2, 3, "2..=3"),
    PureFunctionSpec::exact("omit", 2, "2"),
    PureFunctionSpec::range("padEnd", 2, 3, "2..=3"),
    PureFunctionSpec::range("padStart", 2, 3, "2..=3"),
    PureFunctionSpec::exact("pick", 2, "2"),
    PureFunctionSpec::exact("pluck", 2, "2"),
    PureFunctionSpec::range("plural", 3, 4, "3..=4"),
    PureFunctionSpec::exact("pow", 2, "2"),
    PureFunctionSpec::exact("range", 2, "2"),
    PureFunctionSpec::exact("remap", 5, "5"),
    PureFunctionSpec::exact("repeat", 2, "2"),
    PureFunctionSpec::exact("replace", 3, "3"),
    PureFunctionSpec::exact("reverse", 1, "1"),
    PureFunctionSpec::exact("round", 1, "1"),
    PureFunctionSpec::exact("saturate", 2, "2"),
    PureFunctionSpec::exact("sign", 1, "1"),
    PureFunctionSpec::exact("skip", 2, "2"),
    PureFunctionSpec::range("slice", 2, 3, "2..=3"),
    PureFunctionSpec::range("sortBy", 1, 2, "1..=2"),
    PureFunctionSpec::exact("split", 2, "2"),
    PureFunctionSpec::exact("sqrt", 1, "1"),
    PureFunctionSpec::exact("startsWith", 2, "2"),
    PureFunctionSpec::exact("sum", 1, "1"),
    PureFunctionSpec::exact("take", 2, "2"),
    PureFunctionSpec::exact("trim", 1, "1"),
    PureFunctionSpec::range("truncate", 2, 3, "2..=3"),
    PureFunctionSpec::range("unique", 1, 2, "1..=2"),
    PureFunctionSpec::exact("upper", 1, "1"),
    PureFunctionSpec::exact("values", 1, "1"),
    PureFunctionSpec::exact("zip", 2, "2"),
];

#[inline]
pub(crate) fn lookup_pure_function(name: &str) -> Option<&'static PureFunctionSpec> {
    let idx = PURE_FUNCTIONS
        .binary_search_by_key(&name, |spec| spec.name)
        .ok()?;
    Some(&PURE_FUNCTIONS[idx])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::typecheck::{TypeContext, analyze_source};

    #[test]
    fn catalog_is_strictly_sorted_and_unique() {
        assert_eq!(PURE_FUNCTIONS.len(), 73);
        for pair in PURE_FUNCTIONS.windows(2) {
            assert!(
                pair[0].name < pair[1].name,
                "PURE_FUNCTIONS out of order: {:?} vs {:?}",
                pair[0].name,
                pair[1].name
            );
        }
        for spec in PURE_FUNCTIONS {
            assert_eq!(lookup_pure_function(spec.name), Some(spec));
        }
        assert_eq!(lookup_pure_function("doesNotExist"), None);
    }

    #[test]
    fn parser_typechecker_and_evaluator_agree_on_all_pure_functions() {
        let mut resolver = |_: &str, _: bool| Ok(serde_json::Value::Null);
        let ctx = TypeContext::default();

        for spec in PURE_FUNCTIONS {
            let valid_args = vec!["props.x"; spec.min_arity].join(", ");
            let src_valid = format!(
                "component Check {{ prop x: Any = null; Text {{ text: String({}({valid_args})); }} }}",
                spec.name
            );
            let parsed = crate::parse(&src_valid).unwrap_or_else(|e| panic!("{}: {e}", spec.name));
            let report = analyze_source(&src_valid, &ctx).unwrap();
            assert!(
                !report.diagnostics.iter().any(|d| matches!(
                    d["code"].as_str(),
                    Some("unknown-function" | "invalid-argument-count")
                )),
                "{} failed valid arity diagnostics: {:#?}",
                spec.name,
                report.diagnostics
            );
            assert!(
                parsed["nodes"][0]["props"]["text"]["expression"]["args"][0]["expression"]["kind"]
                    == "call"
            );

            // Too few arguments
            let too_few_count = spec.min_arity - 1;
            let few_args = vec!["props.x"; too_few_count].join(", ");
            let src_few = format!(
                "component Check {{ prop x: Any = null; Text {{ text: String({}({few_args})); }} }}",
                spec.name
            );
            let few_report = analyze_source(&src_few, &ctx).unwrap();
            assert!(
                few_report
                    .diagnostics
                    .iter()
                    .any(|d| d["code"] == "invalid-argument-count"),
                "{} missed invalid-argument-count for {too_few_count} args",
                spec.name
            );
            let few_expr = crate::parse_expression(&format!("{}({few_args})", spec.name)).unwrap();
            let eval_err = crate::evaluate::evaluate(&few_expr, &mut resolver).unwrap_err();
            assert_eq!(
                eval_err.code, "invalid-argument-count",
                "{} evaluator error on {too_few_count} args: {:?}",
                spec.name, eval_err
            );

            // Too many arguments (for bounded arities)
            if let Some(max) = spec.max_arity {
                let too_many_count = max + 1;
                let many_args = vec!["props.x"; too_many_count].join(", ");
                let src_many = format!(
                    "component Check {{ prop x: Any = null; Text {{ text: String({}({many_args})); }} }}",
                    spec.name
                );
                let many_report = analyze_source(&src_many, &ctx).unwrap();
                assert!(
                    many_report
                        .diagnostics
                        .iter()
                        .any(|d| d["code"] == "invalid-argument-count"),
                    "{} missed invalid-argument-count for {too_many_count} args",
                    spec.name
                );
                let many_expr =
                    crate::parse_expression(&format!("{}({many_args})", spec.name)).unwrap();
                let eval_err = crate::evaluate::evaluate(&many_expr, &mut resolver).unwrap_err();
                assert_eq!(
                    eval_err.code, "invalid-argument-count",
                    "{} evaluator error on {too_many_count} args: {:?}",
                    spec.name, eval_err
                );
            }
        }
    }
}
