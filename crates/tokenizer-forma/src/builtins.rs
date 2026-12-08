//! Single authoritative signature catalog for built-in Forma pure functions.
//!
//! Shared across the frontend parser (`is_pure_function`), static expression
//! typechecker (`PureFunction` rules / `infer_call`), and runtime evaluator.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PureFunctionSpec {
    pub function: PureFunction,
    pub name: &'static str,
    pub min_arity: usize,
    pub max_arity: Option<usize>,
    pub arity_label: &'static str,
}

impl PureFunctionSpec {
    #[inline]
    const fn exact(
        function: PureFunction,
        name: &'static str,
        arity: usize,
        arity_label: &'static str,
    ) -> Self {
        Self {
            function,
            name,
            min_arity: arity,
            max_arity: Some(arity),
            arity_label,
        }
    }

    #[inline]
    const fn range(
        function: PureFunction,
        name: &'static str,
        min_arity: usize,
        max_arity: usize,
        arity_label: &'static str,
    ) -> Self {
        Self {
            function,
            name,
            min_arity,
            max_arity: Some(max_arity),
            arity_label,
        }
    }

    #[inline]
    const fn variadic(
        function: PureFunction,
        name: &'static str,
        min_arity: usize,
        arity_label: &'static str,
    ) -> Self {
        Self {
            function,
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

// Keep names and arities in one table; exhaustive matches on PureFunction
// require evaluator and type rules for every entry.
macro_rules! pure_functions {
    ($($function:ident => $kind:ident($($args:expr),+);)+) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub(crate) enum PureFunction { $($function),+ }

        pub(crate) const PURE_FUNCTIONS: &[PureFunctionSpec] = &[
            $(PureFunctionSpec::$kind(PureFunction::$function, $($args),+)),+
        ];
    };
}

pure_functions! {
    ToBool => exact("Bool", 1, "1");
    ToNumber => exact("Number", 1, "1");
    ToString => exact("String", 1, "1");
    Abs => exact("abs", 1, "1");
    All => exact("all", 1, "1");
    Alpha => exact("alpha", 2, "2");
    Any => exact("any", 1, "1");
    Avg => exact("avg", 1, "1");
    Capitalize => exact("capitalize", 1, "1");
    Ceil => exact("ceil", 1, "1");
    Chunk => exact("chunk", 2, "2");
    Clamp => exact("clamp", 3, "3");
    Coalesce => variadic("coalesce", 1, ">= 1");
    Compact => exact("compact", 1, "1");
    Contains => exact("contains", 2, "2");
    Contrast => exact("contrast", 2, "2");
    Count => exact("count", 1, "1");
    Darken => exact("darken", 2, "2");
    Desaturate => exact("desaturate", 2, "2");
    EndsWith => exact("endsWith", 2, "2");
    Entries => exact("entries", 1, "1");
    Find => exact("find", 3, "3");
    First => exact("first", 1, "1");
    Flatten => exact("flatten", 1, "1");
    Floor => exact("floor", 1, "1");
    FormatNumber => range("formatNumber", 1, 2, "1..=2");
    FromEntries => exact("fromEntries", 1, "1");
    GroupBy => exact("groupBy", 2, "2");
    Includes => exact("includes", 2, "2");
    IndexOf => exact("indexOf", 2, "2");
    Invert => exact("invert", 1, "1");
    IsEmpty => exact("isEmpty", 1, "1");
    IsValid => range("isValid", 2, 3, "2..=3");
    Join => range("join", 1, 2, "1..=2");
    Keys => exact("keys", 1, "1");
    Last => exact("last", 1, "1");
    Len => exact("len", 1, "1");
    Lerp => exact("lerp", 3, "3");
    Lighten => exact("lighten", 2, "2");
    Lower => exact("lower", 1, "1");
    Max => variadic("max", 1, ">= 1");
    Merge => variadic("merge", 2, ">= 2");
    Min => variadic("min", 1, ">= 1");
    Mix => range("mix", 2, 3, "2..=3");
    Omit => exact("omit", 2, "2");
    PadEnd => range("padEnd", 2, 3, "2..=3");
    PadStart => range("padStart", 2, 3, "2..=3");
    Pick => exact("pick", 2, "2");
    Pluck => exact("pluck", 2, "2");
    Plural => range("plural", 3, 4, "3..=4");
    Pow => exact("pow", 2, "2");
    Range => exact("range", 2, "2");
    Remap => exact("remap", 5, "5");
    Repeat => exact("repeat", 2, "2");
    Replace => exact("replace", 3, "3");
    Reverse => exact("reverse", 1, "1");
    Round => exact("round", 1, "1");
    Saturate => exact("saturate", 2, "2");
    Sign => exact("sign", 1, "1");
    Skip => exact("skip", 2, "2");
    Slice => range("slice", 2, 3, "2..=3");
    SortBy => range("sortBy", 1, 2, "1..=2");
    Split => exact("split", 2, "2");
    Sqrt => exact("sqrt", 1, "1");
    StartsWith => exact("startsWith", 2, "2");
    Sum => exact("sum", 1, "1");
    Take => exact("take", 2, "2");
    Trim => exact("trim", 1, "1");
    Truncate => range("truncate", 2, 3, "2..=3");
    Unique => range("unique", 1, 2, "1..=2");
    Upper => exact("upper", 1, "1");
    Values => exact("values", 1, "1");
    Zip => exact("zip", 2, "2");
}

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
