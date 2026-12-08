use themoretheless_tokenizer_rush::{RuntimeError, Value, evaluate, evaluate_bytecode};
/// Parity compares one comparable string per evaluation: rendered value or error message.
fn render(result: Result<Value<'_>, RuntimeError>) -> String {
    result
        .map(|value| format!("{value:?}"))
        .unwrap_or_else(|error| error.message)
}

#[test]
fn documented_type_aliases_are_executable() {
    for ty in ["number", "f64", "float"] {
        let source = format!("fn twice(x: {ty}) -> {ty} {{ return x * 2 }} twice(3)");
        assert_eq!(evaluate(&source, 100).unwrap(), Value::Number(6.));
    }
    for ty in ["str", "string"] {
        let source = format!("fn echo(x: {ty}) -> {ty} {{ return x }} echo('hello')");
        assert_eq!(
            evaluate(&source, 100).unwrap(),
            Value::String("hello".into())
        );
        let invalid = format!("const x: {ty} = 3");
        assert!(evaluate(&invalid, 100).is_err());
    }
}

#[test]
fn names_returns_and_missing_fields_have_distinct_semantics() {
    assert_eq!(
        evaluate("const x = 1\nconst $x = 2\nx + $x", 100).unwrap(),
        Value::Number(3.)
    );
    assert_eq!(evaluate("fn f() { 42 }\nf()", 100).unwrap(), Value::Null);
    assert!(
        evaluate("{x: 1}.missing", 100)
            .unwrap_err()
            .message
            .contains("Unknown field")
    );
}

#[test]
fn pipeline_evaluates_input_once() {
    assert_eq!(evaluate("mut calls = 0\nfn next() { calls += 1; return calls }\nfn twice(x) { return x * 2 }\nlet result = next() | twice\n(result, calls)", 300).unwrap(), Value::Tuple(vec![Value::Number(2.), Value::Number(1.)]));
}

#[test]
fn assertions_validate_types_and_preserve_failure_span() {
    assert_eq!(evaluate("assert(true)", 100).unwrap(), Value::Null);
    let source = "assert(false, 'wrong curve')";
    let error = evaluate(source, 100).unwrap_err();
    assert_eq!(error.message, "wrong curve");
    assert_eq!(&source[error.span.start..error.span.end], source);
    for source in [
        "assert(1)",
        "assert(true, 1)",
        "assert()",
        "assert(true, 'x', 3)",
    ] {
        assert!(evaluate(source, 100).is_err(), "{source}");
    }
    assert_eq!(evaluate("true | assert", 100).unwrap(), Value::Null);
}

#[test]
fn assertion_typing_matches_the_bytecode_engine() {
    // Untyped parameters keep the analyzer out of the way, so both engines
    // reach the evaluator and the wording has to agree there.
    for (source, expected) in [
        ("fn f(v) { assert(v) }\nf(true)", "Null"),
        ("fn f(v) { assert(v) }\nf(false)", "Assertion failed"),
        ("fn f(v) { assert(v, 'bad shape') }\nf(false)", "bad shape"),
        (
            "fn f(v) { assert(v) }\nf(1)",
            "Assertion condition must be a boolean",
        ),
        (
            "fn f(v) { assert(v, 'x') }\nf(1)",
            "Assertion condition must be a boolean",
        ),
        (
            "fn f(v) { assert(true, v) }\nf(1)",
            "Assertion message must be a string",
        ),
        ("fn f(v) { assert(true, v) }\nf('m')", "Null"),
    ] {
        let tree_walk = render(evaluate(source, 300));
        let bytecode = render(evaluate_bytecode(source, 300));
        assert_eq!(tree_walk, expected, "tree-walk: {source}");
        assert_eq!(bytecode, expected, "bytecode: {source}");
    }
    for source in ["assert(1)", "assert('x')", "assert(true, 1)", "assert()"] {
        assert!(
            evaluate(source, 300).is_err() && evaluate_bytecode(source, 300).is_err(),
            "{source} must be rejected by both engines"
        );
    }
}

#[test]
fn conditions_and_logic_are_boolean_in_both_engines() {
    // Flow-sensitive analysis pins an untyped parameter to `bool` as soon as the
    // body tests it directly, so the non-boolean value travels through an index
    // the analyzer cannot resolve and both engines check it at execution.
    let opaque = |body: &str, argument: &str| {
        format!("fn f(v, i) {{ let xs = [v]; return {body} }}\nf({argument}, 0)")
    };
    let cases = vec![
        (opaque("if xs[i] { 1 } else { 2 }", "true"), "Number(1.0)"),
        (
            opaque("if xs[i] { 1 } else { 2 }", "1"),
            "Condition must be boolean",
        ),
        (opaque("xs[i] && true", "1"), "Boolean operand required"),
        (opaque("true && xs[i]", "1"), "Boolean operand required"),
        (opaque("false && xs[i]", "1"), "Bool(false)"),
        (opaque("xs[i] || false", "0"), "Boolean operand required"),
        (opaque("true || xs[i]", "0"), "Bool(true)"),
        (opaque("not xs[i]", "2"), "Invalid unary operand"),
        (opaque("not xs[i]", "false"), "Bool(true)"),
        (
            opaque("match 1 { x if (xs[i]) => 2, _ => 3 }", "1"),
            "Match guard must be boolean",
        ),
        (
            opaque("match 1 { x if (xs[i]) => 2, _ => 3 }", "true"),
            "Number(2.0)",
        ),
        ("mut n = 0\nwhile n < 3 { n += 1 }\nn".into(), "Number(3.0)"),
        ("mut n = 0\nwhile n > 0 { n -= 1 }\nn".into(), "Number(0.0)"),
        ("match {a: 1} { {a} => a, _ => 0 }".into(), "Number(1.0)"),
        (
            "match (1, 2) { (x, y) => x + y, _ => 0 }".into(),
            "Number(3.0)",
        ),
        (
            "match Some(1) { Some(x) => x, None => 0 }".into(),
            "Number(1.0)",
        ),
        (
            "match 1 { 1 => 'one', _ => 'other' }".into(),
            r#"String("one")"#,
        ),
    ];
    for (source, expected) in &cases {
        let source = source.as_str();
        let expected = *expected;
        let tree_walk = render(evaluate(source, 300));
        let bytecode = render(evaluate_bytecode(source, 300));
        assert_eq!(tree_walk, expected, "tree-walk: {source}");
        assert_eq!(bytecode, expected, "bytecode: {source}");
    }
    for source in [
        "if 1 { 2 } else { 3 }",
        "let yes = 1\nif yes { 2 }",
        "mut n = 0\nwhile 1 { n += 1; break }\nn",
        "1 && true",
        "true && 1",
        "0 || true",
        "not 1",
        "!1",
        "match 1 { x when 1 => 2, _ => 3 }",
    ] {
        assert!(
            evaluate(source, 300).is_err() && evaluate_bytecode(source, 300).is_err(),
            "{source} must be rejected by both engines"
        );
    }
}

#[test]
fn len_counts_collections_and_unicode_scalars() {
    assert_eq!(
        evaluate(
            "(len([1,2]), len((1,2,3)), len({a:1}), len('Привет🙂'), len('é'), len([]))",
            300
        )
        .unwrap(),
        Value::Tuple(vec![
            Value::Number(2.),
            Value::Number(3.),
            Value::Number(1.),
            Value::Number(7.),
            Value::Number(2.),
            Value::Number(0.)
        ])
    );
    assert!(evaluate("len(42)", 100).is_err());
    assert!(evaluate("len([1], [2])", 100).is_err());
    let source = format!("len('{}')", "a".repeat(1000));
    assert!(
        evaluate(&source, 100)
            .unwrap_err()
            .message
            .contains("Execution limit")
    );
}

#[test]
fn compilation_preserves_the_first_diagnostic_location_and_reason() {
    use themoretheless_tokenizer_rush::{Program, analyze};
    for source in ["const x =", "const x = 1\nx = 2", "fn f(x,x) { return x }"] {
        let parsed = analyze(source);
        let diagnostic = parsed.diagnostics.first().unwrap();
        let error = match Program::compile(source) {
            Ok(_) => panic!("invalid program accepted"),
            Err(error) => error,
        };
        assert_eq!(error.span, diagnostic.span);
        assert!(error.message.contains(diagnostic.code));
        assert!(error.message.contains(diagnostic.message));
    }
}

#[test]
fn record_indexing_uses_computed_string_keys_and_strict_missing_errors() {
    assert_eq!(
        evaluate(
            "const row = {radius:3, height:5}\n['height','radius'] | map(key => row[key]) | toList",
            200
        )
        .unwrap(),
        Value::List(vec![Value::Number(5.), Value::Number(3.)])
    );
    assert_eq!(evaluate("{label:null}['label']", 100).unwrap(), Value::Null);
    assert!(
        evaluate("{x:1}['y']", 100)
            .unwrap_err()
            .message
            .contains("Unknown field")
    );
    assert!(
        evaluate("{x:1}[0]", 100)
            .unwrap_err()
            .message
            .contains("must be a string")
    );
    assert!(evaluate("[1]['0']", 100).is_err());
}

#[test]
fn unicode_escapes_decode_scalars_and_reject_invalid_sequences() {
    assert_eq!(
        evaluate(r#""\u{41}\u{44f}\u{1F642}\u{0}""#, 100).unwrap(),
        Value::String("Aя🙂\0".into())
    );
    for source in [
        r#""\u{}""#,
        r#""\u{D800}""#,
        r#""\u{110000}""#,
        r#""\u{0000000}""#,
        r#""\u{gg}""#,
        r#""\u0041""#,
        r#""\u{41""#,
    ] {
        assert!(evaluate(source, 100).is_err(), "{source}");
    }
    assert_eq!(
        evaluate(r#"{"\u{61}": 3}['a']"#, 100).unwrap(),
        Value::Number(3.)
    );
}

#[test]
fn string_work_consumes_budget_before_allocating_results() {
    let literal = format!("'{}'", "a".repeat(1000));
    assert!(
        evaluate(&literal, 100)
            .unwrap_err()
            .message
            .contains("Execution limit")
    );
    assert!(evaluate(&literal, 1100).is_ok());
    let doubling = "mut text = 'x'\nfor i in range(0,20) { text = text + text }\nlen(text)";
    assert!(
        evaluate(doubling, 10000)
            .unwrap_err()
            .message
            .contains("Execution limit")
    );
    assert_eq!(
        evaluate("'ab' + '🙂'", 100).unwrap(),
        Value::String("ab🙂".into())
    );
}

#[test]
fn module_result_belongs_to_the_final_statement() {
    for source in [
        "",
        "42; if false { 7 }",
        "42; while false {}",
        "42; for x in [] {}",
    ] {
        assert_eq!(evaluate(source, 200).unwrap(), Value::Null, "{source}");
    }
    assert_eq!(evaluate("let x = 7", 200).unwrap(), Value::Number(7.));
    assert_eq!(
        evaluate("if true { let x = 7 }", 200).unwrap(),
        Value::Number(7.)
    );
    assert_eq!(
        evaluate("if false { 1 } else { 2 }", 200).unwrap(),
        Value::Number(2.)
    );
    assert_eq!(
        evaluate("fn f() { 42; if false { 7 } }\nf()", 200).unwrap(),
        Value::Null
    );
}

#[test]
fn import_has_null_result_on_initial_and_cached_loads() {
    use themoretheless_tokenizer_rush::{CancellationToken, Program};
    let library = Program::compile("{answer:42}").unwrap();
    for source in [
        "42; import library",
        "import library\nfn f() { 42; import library }\nf()",
        "import library\nif true { 42; import library }",
    ] {
        let main = Program::compile(source).unwrap();
        assert_eq!(
            main.run_with_modules(
                1000,
                &CancellationToken::default(),
                &[],
                &[],
                &[("library", &library)]
            )
            .unwrap(),
            Value::Null,
            "{source}"
        );
    }
}

#[test]
fn calls_evaluate_callee_then_arguments_from_left_to_right() {
    let source = "mut order = 0\nfn mark(n) { order = order * 10 + n; return n }\nfn choose() { mark(1); return (a,b) => a+b }\nlet value = choose()(mark(2), mark(3))\n(value, order)";
    assert_eq!(
        evaluate(source, 1000).unwrap(),
        Value::Tuple(vec![Value::Number(5.), Value::Number(123.)])
    );
    let source = "mut order = 0\nfn mark(n) { order = order * 10 + n; return n }\nfn add(a,b) { return a+b }\nlet value = mark(1) | add(mark(2)) | add(mark(3))\n(value,order)";
    assert_eq!(
        evaluate(source, 1000).unwrap(),
        Value::Tuple(vec![Value::Number(6.), Value::Number(123.)])
    );
}

#[test]
fn lexical_snapshots_mutable_cells_and_assignment_scope_are_explicit() {
    let source = "const x = 1\nconst f = () => x\nfn g() { const x = 2; return f() }\ng()";
    assert_eq!(evaluate(source, 300).unwrap(), Value::Number(1.));
    assert!(evaluate("fn f() { return later }\nlet later = 3\nf()", 300).is_err());
    for source in [
        "mut xs = [1]\nxs[0] = 2\nxs[0]",
        "mut row = {x:1}\nrow.x = 2\nrow.x",
    ] {
        assert_eq!(evaluate(source, 300).unwrap(), Value::Number(2.));
    }
    for source in ["let xs = [1]\nxs[0] = 2", "let row = {x:1}\nrow.x = 2"] {
        let message = evaluate(source, 300).unwrap_err().message;
        assert!(
            message.contains("Assignment requires a mutable variable")
                || message.contains("immutable binding"),
            "{message}"
        );
    }
    assert_eq!(
        evaluate("mut x = 1\nlet f = () => x\nx = 2\nf()", 300).unwrap(),
        Value::Number(2.)
    );
}

#[test]
fn shared_environments_keep_call_frames_and_snapshots_independent() {
    let source = r#"
        fn factory(seed) {
            mut count = seed
            let read = () => count
            let next = () => count += 1
            return (read, next)
        }
        let (read_a, next_a) = factory(10)
        let (read_b, next_b) = factory(100)
        assert(next_a() == 11)
        assert(read_a() == 11)
        assert(read_b() == 100)
        assert(next_b() == 101)
        let saved = toList(map([1,2,3], x => (() => x)))
        assert(saved[0]() == 1)
        assert(saved[1]() == 2)
        assert(saved[2]() == 3)
        let outer = 7
        let snapshot = () => outer
        if true {
            let outer = 8
            assert(snapshot() == 7)
        }
        fn factorial(n) {
            if n == 0 { return 1 }
            return n * factorial(n - 1)
        }
        assert(factorial(6) == 720)
        read_a() + read_b()
    "#;
    let source = source
        .lines()
        .map(|line| line.strip_prefix("        ").unwrap_or(line))
        .collect::<Vec<_>>()
        .join("\n");
    let program = themoretheless_tokenizer_rush::Program::compile(&source).unwrap();
    for _ in 0..2 {
        assert_eq!(
            program.run(10000, &Default::default(), &[]).unwrap(),
            themoretheless_tokenizer_rush::Value::Number(112.)
        );
    }
}
