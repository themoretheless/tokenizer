#![cfg(feature = "runtime")]

use std::collections::HashSet;
use themoretheless_tokenizer_rush::{Builtin, Value, builtin_catalog, evaluate};

fn check_both(source: &str) {
    assert_eq!(
        evaluate(source, 5000).unwrap(),
        Value::Bool(true),
        "{source}"
    );
    #[cfg(feature = "vm")]
    assert_eq!(
        themoretheless_tokenizer_rush::evaluate_bytecode(source, 5000).unwrap(),
        Value::Bool(true),
        "{source}"
    );
}

#[test]
fn every_named_query_is_callable_and_agrees_with_its_contract() {
    let predicates = [
        ("Lt", ", 3", "2", "3"),
        ("Le", ", 3", "3", "4"),
        ("Gt", ", 3", "4", "3"),
        ("Ge", ", 3", "3", "2"),
        ("Between", ", 2, 4", "4", "5"),
        ("Outside", ", 2, 4", "5", "2"),
        ("Positive", "", "1", "0"),
        ("Negative", "", "-1", "0"),
        ("Zero", "", "0", "-1"),
        ("Even", "", "-2", "1.5"),
        ("Odd", "", "-3", "2"),
        ("Integral", "", "3", "1.5"),
        ("StartsWith", ", 'ab'", "'abc'", "'cab'"),
        ("EndsWith", ", 'ab'", "'cab'", "'abc'"),
        ("TextEq", ", 'yes'", "'yes'", "'YES'"),
        ("EmptyText", "", "''", "' '"),
        ("Number", "", "int(3)", "true"),
        ("Int", "", "int(3)", "3.0"),
        ("Float", "", "3.0", "int(3)"),
        ("Bool", "", "false", "null"),
        ("True", "", "true", "false"),
        ("False", "", "false", "true"),
        ("Null", "", "null", "None()"),
        ("String", "", "'abc'", "['abc']"),
        ("List", "", "[1]", "(1, 2)"),
        ("Tuple", "", "(1, 2)", "[1, 2]"),
        ("Record", "", "{x: 1}", "[1]"),
        ("Some", "", "Some(null)", "None()"),
        ("None", "", "None()", "null"),
        ("Ok", "", "Ok(0)", "Err(0)"),
        ("Err", "", "Err(0)", "Ok(0)"),
        ("HasKey", ", 'x'", "{x: null}", "{y: 1}"),
    ];
    let actions = [
        ("first", "Some(a)"),
        ("last", "Some(a)"),
        ("single", "None()"),
        ("count", "2"),
        ("any", "true"),
        ("all", "false"),
        ("none", "false"),
        ("firstIndex", "Some(0)"),
        ("lastIndex", "Some(2)"),
        ("indices", "[0, 2]"),
        ("collect", "[a, a]"),
        ("reject", "[b]"),
        ("takeWhile", "[a]"),
        ("skipWhile", "[b, a]"),
        ("takeUntil", "[]"),
        ("skipUntil", "[a, b, a]"),
        ("partition", "([a, a], [b])"),
    ];
    let mut tested = HashSet::new();
    for (suffix, args, yes, no) in predicates {
        for (prefix, expected) in actions {
            let name = format!("{prefix}{suffix}");
            let consume = if expected.starts_with('[') {
                " | toList"
            } else {
                ""
            };
            let source = format!(
                "let a = {yes}\nlet b = {no}\n({name}(iter([a,b,a]){args}){consume}) == {expected}"
            );
            check_both(&source);
            assert!(tested.insert(name));
        }
    }
    let all: Vec<_> = builtin_catalog()
        .iter()
        .filter(|(_, b)| matches!(b, Builtin::Query(_, _)))
        .collect();
    assert_eq!(all.len(), 544);
    assert_eq!(all.len(), tested.len());
    assert!(all.into_iter().all(|(name, _)| tested.contains(*name)));
}

#[test]
fn query_bounds_empty_sources_and_short_circuiting() {
    for source in [
        "([] | allPositive) == true",
        "([] | anyNull) == false",
        "([] | singleString) == None()",
        "([null] | singleNull) == Some(null)",
        "([1, 2, 3] | takeUntilGe(2) | toList) == [1]",
        "([1, 2, 3] | skipUntilGe(2) | toList) == [2, 3]",
        "(range_iter(0, 1000000000) | firstGt(3)) == Some(4)",
        "(range_iter(0, 1000000000) | singlePositive) == None()",
        "const query = partitionOdd\nquery([1,2,3]) == ([1,3],[2])",
        "fn firstGt(xs, n) { return 42 }\nfirstGt([], 3) == 42",
        "toList(collectGt([int('9007199254740993')], 9007199254740992)) == [int('9007199254740993')]",
        "toList(collectOutside([null, 'x', 0, 2, 4], 1, 3)) == [0, 4]",
    ] {
        check_both(source);
    }
    for source in [
        "countLt([])",
        "firstGt([], 'x')",
        "collectBetween([], 4, 2)",
        "partitionHasKey([], 1)",
        "anyList(false)",
        "countPositive(range_iter(0, 1000000000))",
    ] {
        assert!(evaluate(source, 100).is_err(), "{source}");
        #[cfg(feature = "vm")]
        assert!(
            themoretheless_tokenizer_rush::evaluate_bytecode(source, 100).is_err(),
            "{source}"
        );
    }
}

#[cfg(feature = "vm")]
#[test]
fn bytecode_queries_enforce_output_limits() {
    use themoretheless_tokenizer_rush::{BytecodeProgram, ExecutionLimits};
    let program = BytecodeProgram::compile("range_iter(0, 10000) | collectEven | toList").unwrap();
    let limits = ExecutionLimits {
        max_collection_items: 2,
        ..ExecutionLimits::new(5000)
    };
    assert_eq!(
        program
            .execute_with_limits(limits, None)
            .unwrap_err()
            .message,
        "Collection item limit exceeded"
    );
}
