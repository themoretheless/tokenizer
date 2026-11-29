#![cfg(feature = "runtime")]
use themoretheless_tokenizer_rush::{Builtin, Value, builtin_catalog, evaluate};

#[test]
fn standalone_collection_examples() {
    let mut failures = Vec::new();
    let mut standalone = std::collections::HashSet::new();
    let mut all = std::collections::HashSet::new();
    for (name, builtin) in builtin_catalog() {
        assert!(all.insert(*name), "duplicate builtin {name}");
        let (call, expected) = match builtin {
            Builtin::Routine(id) => id.example(),
            Builtin::Collection(op) => op.example(),
            _ => continue,
        };
        assert!(!name.contains('_'));
        standalone.insert(*name);
        assert!(call.contains(name));
        let sequence = builtin.returns_sequence() && !call.ends_with("| toList");
        let script = if sequence {
            format!("let result: sequence = {call}\ntoList(result) == ({expected})")
        } else {
            format!("({call}) == ({expected})")
        };
        let mut check =
            |backend, result: Result<Value<'_>, themoretheless_tokenizer_rush::RuntimeError>| {
                if !matches!(result, Ok(Value::Bool(true))) {
                    failures.push(format!(
                        "{name} {backend}: {}",
                        match result {
                            Err(e) => e.message,
                            Ok(v) => format!("{v:?} for {script}"),
                        }
                    ));
                }
            };
        check("AST", evaluate(&script, 1_000_000));
        #[cfg(feature = "vm")]
        check(
            "VM",
            themoretheless_tokenizer_rush::evaluate_bytecode(&script, 1_000_000),
        );
    }
    assert!(standalone.len() >= 500);
    for required in [
        "union",
        "intersect",
        "except",
        "concat",
        "chunk",
        "window",
        "pairwise",
    ] {
        assert!(standalone.contains(required));
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn collection_boundaries() {
    for (source, expected) in [
        ("[1,2,3,4,5,6] | window(2,4)", "[[1,2],[5,6]]"),
        ("[] | chunk(2)", "[]"),
        ("[1,2] | window(3)", "[]"),
        ("range_iter(0,5) | chunk(2)", "[[0,1],[2,3],[4]]"),
        ("[{a:1},null,{a:1}] | union([null])", "[{a:1},null]"),
        ("[1,2,3] | intersect([])", "[]"),
    ] {
        let script = format!("(({source}) | toList) == ({expected})");
        assert!(
            matches!(evaluate(&script, 10000), Ok(Value::Bool(true))),
            "{source}"
        );
        #[cfg(feature = "vm")]
        assert!(
            matches!(
                themoretheless_tokenizer_rush::evaluate_bytecode(&script, 10000),
                Ok(Value::Bool(true))
            ),
            "{source}"
        );
    }
    for source in [
        "[] | chunk(0)",
        "[] | window(2,0)",
        "[] | window(-1)",
        "[] | window(1.5)",
    ] {
        assert!(evaluate(source, 10000).is_err(), "{source}");
        #[cfg(feature = "vm")]
        assert!(
            themoretheless_tokenizer_rush::evaluate_bytecode(source, 10000).is_err(),
            "{source}"
        );
    }
}

#[test]
fn lazy_collection_pipelines() {
    for (op, expected, reads) in [
        ("concat(iter([9]))", "[0,1]", 2),
        ("union(iter([9]))", "[0,1]", 2),
        ("intersect([1,3,8])", "[1,3]", 4),
        ("except([1])", "[0,2]", 3),
        ("chunk(3)", "[[0,1,2],[3,4,5]]", 6),
        ("window(3,2)", "[[0,1,2],[2,3,4]]", 5),
    ] {
        let s = format!(
            "mut reads=0\nfn seen(x) {{ reads+=1; return x }}\nlet s=range_iter(0,100000000) | map(seen) | {op} | take(2)\nlet before=reads\nlet a=toList(s)\nlet b=toList(s)\n(before,reads,a,b)==(0,{}, {expected},{expected})",
            2 * reads
        );
        assert_eq!(evaluate(&s, 3000).unwrap(), Value::Bool(true), "{op}");
        #[cfg(feature = "vm")]
        assert_eq!(
            themoretheless_tokenizer_rush::evaluate_bytecode(&s, 3000).unwrap(),
            Value::Bool(true),
            "{op}"
        );
    }
}

#[test]
fn list_inputs_produce_sequences_and_nested_plans_obey_the_depth_limit() {
    for op in [
        "union([2])",
        "intersect([1])",
        "except([])",
        "concat([2])",
        "chunk(2)",
        "window(2)",
    ] {
        let source = format!("[1,2] | {op}");
        assert!(
            matches!(evaluate(&source, 1000).unwrap(), Value::Sequence(_)),
            "{op}"
        );
        #[cfg(feature = "vm")]
        assert!(
            matches!(
                themoretheless_tokenizer_rush::evaluate_bytecode(&source, 1000).unwrap(),
                Value::BytecodeSequence(_)
            ),
            "{op}"
        );
    }
    let source = "mut s=iter([1]); for i in range_iter(0,1000) {s=concat(s,[])}; toList(take(s,1))";
    assert!(
        evaluate(source, 100000)
            .unwrap_err()
            .message
            .contains("nesting limit")
    );
    #[cfg(feature = "vm")]
    assert!(
        themoretheless_tokenizer_rush::evaluate_bytecode(source, 100000)
            .unwrap_err()
            .message
            .contains("nesting limit")
    );
}

#[test]
fn collection_factories_defer_callbacks_and_restart() {
    for (expression, count, values) in [
        (
            "range(0,1000000000) | map(visit) | mergeSorted([1000000001])",
            2,
            "[0,1]",
        ),
        ("range(0,1000000000) | map(visit) | powerSet", 1, "[[],[0]]"),
        (
            "range(0,1000000000) | map(visit) | zipLongest([5],9)",
            2,
            "[(0,5),(1,9)]",
        ),
        ("[3,1,2] | map(visit)", 2, "[3,1]"),
        ("[3,1,2] | filter(x=>visit(x)>1)", 3, "[3,2]"),
        ("[3,1,2] | orderBy(visit)", 3, "[1,2]"),
        (
            "range(0,1000000000) | map(visit) | cumulativeSum",
            2,
            "[0,1]",
        ),
        ("range(0,1000000000) | map(visit) | collectEven", 3, "[0,2]"),
        (
            "range(0,1000000000) | map(visit) | mapIndexed((i,x)=>i+x)",
            2,
            "[0,2]",
        ),
        (
            "[1,2,3] | flat_map(x=>range(0,1000000000) | map(visit))",
            2,
            "[0,1]",
        ),
        (
            "[1,2,3] | joinBy([1,1,1],x=>x,y=>y,(x,y)=>visit(y))",
            2,
            "[1,1]",
        ),
    ] {
        let script = format!(
            "mut n=0\nfn visit(x) {{n+=1; return x}}\nlet s={expression}\nlet empty=toList(take(s,0))\nlet before=n\nlet a=toList(take(s,2))\nlet first=n\nlet b=toList(take(s,2))\n(empty,before,first,n,a,b)==([],0,{count},{},{values},{values})",
            count * 2
        );
        assert_eq!(
            evaluate(&script, 5000).unwrap(),
            Value::Bool(true),
            "{expression}"
        );
        #[cfg(feature = "vm")]
        assert_eq!(
            themoretheless_tokenizer_rush::evaluate_bytecode(&script, 5000).unwrap(),
            Value::Bool(true),
            "{expression}"
        );
    }
}
