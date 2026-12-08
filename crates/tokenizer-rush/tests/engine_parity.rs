//! Cross-engine parity for programs where the tree-walk and the Bytecode VM
//! must accept, reject and produce exactly the same result.
#![cfg(feature = "vm")]

use themoretheless_tokenizer_rush::{
    CancellationToken, ExecutionLimits, Program, RuntimeError, Value,
};

type Outcome<'s> = std::result::Result<Value<'s>, RuntimeError>;

fn run_with(source: &str, limits: ExecutionLimits, use_vm: bool) -> Outcome<'_> {
    let program = match Program::compile(source) {
        Ok(program) => program,
        Err(error) => panic!("compile {source:?}: {}", error.message),
    };
    program.run_with_limits(
        limits.with_vm(use_vm),
        &CancellationToken::default(),
        &[],
        &[],
        &[],
    )
}

fn run(source: &str) -> (Outcome<'_>, Outcome<'_>) {
    let limits = ExecutionLimits::new(1_000_000);
    (
        run_with(source, limits, false),
        run_with(source, limits, true),
    )
}

fn assert_both(source: &str, expected: Value<'_>) {
    let (tree, vm) = run(source);
    assert_eq!(tree.as_ref(), Ok(&expected), "tree-walk: {source}");
    assert_eq!(vm.as_ref(), Ok(&expected), "bytecode: {source}");
}

fn engine(use_vm: bool) -> &'static str {
    if use_vm { "bytecode" } else { "tree-walk" }
}

fn assert_both_error(source: &str, limits: ExecutionLimits, message: &str) {
    for use_vm in [false, true] {
        match run_with(source, limits, use_vm) {
            Ok(value) => panic!("{} accepted {source}: {value:?}", engine(use_vm)),
            Err(error) => assert!(
                error.message.contains(message),
                "{}: {} for {source}",
                engine(use_vm),
                error.message
            ),
        }
    }
}

#[test]
fn list_concatenation_and_annotation_free_growth_agree() {
    assert_both(
        "[1] + [2]",
        Value::List(vec![Value::Number(1.0), Value::Number(2.0)]),
    );
    assert_both(
        "mut rows = []\nrows += [[1, 2]]\nrows",
        Value::List(vec![Value::List(vec![
            Value::Number(1.0),
            Value::Number(2.0),
        ])]),
    );
    assert_both("[] + [1]", Value::List(vec![Value::Number(1.0)]));
}

#[test]
fn destructured_parameters_bind_in_both_engines() {
    assert_both(
        "fn f({x, y}) { return x + y }\nf({x: 1, y: 2})",
        Value::Number(3.0),
    );
    assert_both(
        "fn f((a, b)) { return a + b }\nf((1, 2))",
        Value::Number(3.0),
    );
    assert_both("let f = ({x}) => x\nf({x: 5})", Value::Number(5.0));
}

#[test]
fn fixed_arity_wrappers_do_not_consume_the_allocation_budget() {
    let limits = ExecutionLimits {
        max_allocated_bytes: 10,
        ..ExecutionLimits::new(1_000)
    };
    for source in ["Some(1)", "Ok(1)", "Err(1)"] {
        for use_vm in [false, true] {
            assert!(
                run_with(source, limits, use_vm).is_ok(),
                "{} rejected {source}",
                engine(use_vm)
            );
        }
    }
}

#[test]
fn record_keys_and_constant_records_respect_the_budgets() {
    let strings = ExecutionLimits {
        max_string_bytes: 2,
        ..ExecutionLimits::new(1_000)
    };
    assert_both_error("{\"longkey\": 1}", strings, "String byte limit exceeded");

    let items = ExecutionLimits {
        max_collection_items: 2,
        ..ExecutionLimits::new(1_000)
    };
    assert_both_error(
        "{a: 1, b: 2, c: 3}",
        items,
        "Collection item limit exceeded",
    );
}

#[test]
fn collect_checks_the_requested_maximum_before_opening_the_source() {
    let items = ExecutionLimits {
        max_collection_items: 2,
        ..ExecutionLimits::new(1_000)
    };
    assert_both_error(
        "collect(iter([1]), 100)",
        items,
        "Collection item limit exceeded",
    );
}

#[test]
fn json_parse_accepts_the_same_nesting_in_both_engines() {
    let deep = format!("{}1{}", "[".repeat(128), "]".repeat(128));
    let source = format!("json_parse({deep:?})");
    let (tree, vm) = run(&source);
    assert!(tree.is_ok(), "{tree:?}");
    assert_eq!(vm.as_ref(), tree.as_ref());
}

#[test]
fn non_option_propagation_is_rejected_at_compile_time() {
    for source in ["fn f() { return 1? }\nf()", "fn f() { return \"s\"? }\nf()"] {
        match Program::compile(source) {
            Ok(_) => panic!("{source} compiled"),
            Err(error) => assert!(
                error.message.contains("? requires Option or Result"),
                "{source}: {}",
                error.message
            ),
        }
    }
}

#[test]
fn the_cycle_collector_keeps_a_live_cell_shared_by_sibling_closures() {
    // Two sibling `fn`s share one `Rc<Vec<Closure>>`. The collector used to add
    // an edge from every function to every sibling environment, over-counting
    // `incoming` and nulling the still-live `counter` cell.
    let script = r#"
fn make() {
    mut counter = 41
    fn inner() {
        fn a(flag) { if flag { return b } return counter }
        fn b() { return a }
        return (a, b)
    }
    return inner()
}
fn build() {
    let (a1, b1) = make()
    let x = b1()
    let y = a1(true)
    mut cyc = []
    cyc = [a1, b1, () => cyc]
    return (x, y)
}
let (x, y) = build()
let before = x(false)
mut k = 0
while k < 300 { mut t = k; k += 1 }
(before, x(false))
"#;
    assert_both(
        script,
        Value::Tuple(vec![Value::Number(41.0), Value::Number(41.0)]),
    );
}
