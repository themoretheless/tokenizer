#![cfg(all(feature = "jit", not(target_arch = "wasm32")))]

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use themoretheless_tokenizer_rush::{
    BytecodeProgram, CancellationToken, ExecutionLimits, Program, Value,
};

fn assert_jit_parity(source: &str, budget: usize) -> Value<'static> {
    let bc = BytecodeProgram::compile(source).expect("bytecode compile succeeds");
    assert!(
        bc.compile_jit(),
        "expected program to be JIT-eligible:\n{source}"
    );
    let jit_val = bc.execute(budget).expect("JIT execution succeeds");
    let vm_val = bc.execute_vm(budget).expect("VM execution succeeds");
    let ast = Program::compile(source).expect("AST compile succeeds");
    let ast_val = ast
        .run(budget, &CancellationToken::default(), &[])
        .expect("AST execution succeeds");

    assert_values_close(&jit_val, &vm_val, source);
    assert_values_close(&jit_val, &ast_val, source);
    jit_val
}

fn assert_jit_err_parity(source: &str, budget: usize, expected_substr: &str) {
    let bc = BytecodeProgram::compile(source).expect("bytecode compile succeeds");
    assert!(
        bc.compile_jit(),
        "expected error test program to be JIT-eligible:\n{source}"
    );
    let jit_err = bc.execute(budget).expect_err("JIT should fail");
    let vm_err = bc.execute_vm(budget).expect_err("VM should fail");
    assert!(
        jit_err.message.contains(expected_substr),
        "expected JIT error containing {expected_substr:?}, got {:?}",
        jit_err.message
    );
    assert_eq!(jit_err.message, vm_err.message, "error parity mismatch");
}

fn assert_values_close(a: &Value<'_>, b: &Value<'_>, ctx: &str) {
    match (a, b) {
        (Value::Int(x), Value::Int(y)) => assert_eq!(x, y, "{ctx}"),
        (Value::Number(x), Value::Number(y)) => {
            assert!((x - y).abs() < 1e-9, "{ctx}: {x} vs {y}");
            if *x == 0.0 && *y == 0.0 {
                assert_eq!(x.is_sign_negative(), y.is_sign_negative(), "{ctx}");
            }
        }
        (Value::Bool(x), Value::Bool(y)) => assert_eq!(x, y, "{ctx}"),
        (Value::Null, Value::Null) => {}
        (Value::Vector(vx), Value::Vector(vy)) => {
            assert_eq!(vx.len(), vy.len(), "{ctx}");
            for (x, y) in vx.iter().zip(vy.iter()) {
                assert!((x - y).abs() < 1e-9, "{ctx}: vec {vx:?} vs {vy:?}");
            }
        }
        _ => assert_eq!(a, b, "{ctx}"),
    }
}

#[test]
fn jit_compiles_and_matches_all_seven_benchmarks() {
    let cases = [
        (
            "fib(18)",
            r#"
fn fib(n: int) -> int {
    if n <= 1 { return n }
    return fib(n - 1) + fib(n - 2)
}
fib(18)
"#,
            1_000_000,
        ),
        (
            "branch_loop",
            r#"
mut acc = 0
for i in range_iter(0, 2000) {
    if i % 2 == 0 { acc += i * 3 } else { acc -= i }
}
acc
"#,
            500_000,
        ),
        (
            "math_locals",
            r#"
mut acc = 1.0
for i in range_iter(1, 1000) {
    let term = (i * 3 + 7) % 17
    acc = (acc * 1.01 + term) % 1000.0
}
acc
"#,
            500_000,
        ),
        (
            "lazy_pipeline",
            r#"
range_iter(0, 2000) | map(x => x * 2) | filter(x => x % 3 == 0) | fold(0, (sum, x) => sum + x)
"#,
            500_000,
        ),
        (
            "closures_upvalue",
            r#"
fn make_counter(step) {
    mut n = 0
    return () => n += step
}
const next = make_counter(3)
mut total = 0
for i in range_iter(0, 1000) {
    total += next()
}
total
"#,
            500_000,
        ),
        (
            "structs_vec3",
            r#"
struct Particle { pos: vec3, weight: f64 }
mut acc = 0.0
for i in range_iter(0, 500) {
    let x = i * 0.01
    let p = Particle({ pos: vec3(x, sin(x), cos(x)), weight: 1.5 })
    acc += dot(p.pos, p.pos) * p.weight
}
acc
"#,
            500_000,
        ),
        (
            "arena_scratch",
            r#"
const frame = arena("frame", 32, false, true)
mut cur = 0
fn step_frame() {
    mut a = cur * 2
    mut b = a + 5
    return a + b
}
mut total = 0
for i in range_iter(0, 500) {
    cur = i
    total += arena_run(frame, step_frame)
}
total
"#,
            500_000,
        ),
    ];

    for (name, src, budget) in cases {
        let val = assert_jit_parity(src, budget);
        assert!(!matches!(val, Value::Null), "{name} returned null");
    }
}

#[test]
fn jit_int_arithmetic_bitwise_and_comparisons() {
    let src = r#"
let a: int = 42i
let b: int = -7i
let c: int = (a + b) * 3i - (a / 5i) + (a % 5i)
let bits: int = ((c & 0xFFi) ^ 0x0Fi) << 2i >> 1i
let inv: int = ~bits
let powv: int = 2i ** 10i
let mixed = (10i == 10.0) && (10i < 10.5) && (10.5 > 10i) && (10i != 10.1)
if mixed { powv + inv } else { 0i }
"#;
    let res = assert_jit_parity(src, 10_000);
    assert!(matches!(res, Value::Int(_)));
}

#[test]
fn jit_vectors_swizzles_math_and_pipelines() {
    let src = r#"
let v1 = vec3(1.0, 2.0, 3.0)
let v2 = vec3(4.0, -1.0, 2.0)
let v3 = (v1 + v2) * 2.0 - vec3(1.0, 1.0, 1.0)
let c = cross(v1, v2)
let l = lerp(v1, v2, 0.25)
let s = dot(v3, c) + dot(l.xy, vec2(3.0, 4.0)) + l.z
let m = clamp(sqrt(abs_val(s)) + smoothstep(0.0, 10.0, 4.5) + deg(90.0), 0.0, 1000.0)
let p = range_iter(0, 20) | filter(x => x % 2 == 0) | map(x => x + 1) | sum
let cnt = range_iter(0, 20) | filter(x => x % 2 == 0) | count
m + p + cnt
"#
    .replace("abs_val(s)", "if s < 0.0 { -s } else { s }");
    assert_jit_parity(&src, 50_000);
}

#[test]
fn jit_negative_and_fractional_modulo_and_ranges() {
    assert_jit_parity("-7 % 3", 1000);
    assert_jit_parity("7.5 % 2.5", 1000);
    assert_jit_parity("-7.5 % 2.0", 1000);
    assert_jit_parity(
        r#"
mut s = 0.0
for x in range_iter(10.0, 0.0, -2.5) {
    s += x
}
s
"#,
        10_000,
    );
    assert_jit_parity(
        r#"
mut i = 0
mut sum = 0
while i < 20 {
    i += 1
    if i % 3 == 0 { continue }
    if i > 14 { break }
    sum += i
}
sum
"#,
        10_000,
    );
}

#[test]
fn jit_nested_closures_and_loop_scoped_captures() {
    let src = r#"
fn make_acc(init) {
    mut total = init
    fn inc(delta) {
        total += delta
        return total
    }
    return inc
}
const c1 = make_acc(10)
const c2 = make_acc(100)
mut out = 0
for i in range_iter(0, 5) {
    out += c1(i) + c2(i * 2)
}
out
"#;
    assert_jit_parity(src, 10_000);
}

#[test]
fn jit_error_parity_for_arithmetic_and_range_failures() {
    assert_jit_err_parity("1i / 0i", 1000, "Division by zero");
    assert_jit_err_parity("1.0 / 0.0", 1000, "Division by zero");
    assert_jit_err_parity("1.0 % 0.0", 1000, "Division by zero");
    assert_jit_err_parity("9223372036854775807i + 1i", 1000, "Integer overflow");
    assert_jit_err_parity(
        "(-9223372036854775807i - 1i) / -1i",
        1000,
        "Integer overflow",
    );
    assert_jit_err_parity("-(-9223372036854775807i - 1i)", 1000, "Integer overflow");
    assert_jit_err_parity("1i << -1i", 1000, "Invalid shift count");
    assert_jit_err_parity("1i << 64i", 1000, "Invalid shift count");
    assert_jit_err_parity("2i ** -1i", 1000, "Negative exponent in integer power");
    assert_jit_err_parity("1e308 * 10.0", 1000, "Non-finite arithmetic result");
    assert_jit_err_parity(
        "for i in range_iter(0, 10, 0) {}",
        1000,
        "Range step must be nonzero",
    );
}

#[test]
fn jit_enforces_fuel_cancellation_depth_and_arena_budgets() {
    // 1. Fuel limit
    let inf = BytecodeProgram::compile("while true {}").unwrap();
    assert!(inf.compile_jit());
    let err = inf.execute(50).unwrap_err();
    assert_eq!(err.message, "Execution limit exceeded");

    // 2. Pre-cancelled token
    let token = CancellationToken::default();
    token.cancel();
    let err = inf
        .execute_with_limits(ExecutionLimits::new(100_000), Some(&token))
        .unwrap_err();
    assert_eq!(err.message, "Execution cancelled");

    // 3. Cross-thread cancellation inside running JIT loop
    let bg_prog = BytecodeProgram::compile("mut x = 0; while x >= 0 { x += 1 }; x").unwrap();
    assert!(bg_prog.compile_jit());
    let cancel_bg = CancellationToken::default();
    let cancel_clone = cancel_bg.clone();
    let started = Arc::new(AtomicBool::new(false));
    let started_clone = started.clone();
    let handle = std::thread::spawn(move || {
        while !started_clone.load(Ordering::Relaxed) {
            std::thread::yield_now();
        }
        std::thread::sleep(Duration::from_millis(5));
        cancel_clone.cancel();
    });
    started.store(true, Ordering::Relaxed);
    let err = bg_prog
        .execute_with_limits(ExecutionLimits::new(1_000_000_000), Some(&cancel_bg))
        .unwrap_err();
    handle.join().unwrap();
    assert_eq!(err.message, "Execution cancelled");

    // 4. Max recursion depth (non-tail recursion overflows; tail recursion reuses frame)
    let tail_rec = BytecodeProgram::compile(
        r#"
fn tail_dive(n: int) -> int {
    if n <= 0 { return 0i }
    return tail_dive(n - 1i)
}
tail_dive(200i)
"#,
    )
    .unwrap();
    assert!(tail_rec.compile_jit());
    let tail_limits = ExecutionLimits {
        max_depth: 16,
        ..ExecutionLimits::new(1_000_000)
    };
    assert_eq!(
        tail_rec.execute_with_limits(tail_limits, None).unwrap(),
        tail_rec.execute_vm_with_limits(tail_limits, None).unwrap()
    );

    let rec = BytecodeProgram::compile(
        r#"
fn dive(n: int) -> int {
    if n <= 0 { return 0i }
    return 1i + dive(n - 1i)
}
dive(200i)
"#,
    )
    .unwrap();
    assert!(rec.compile_jit());
    let err = rec
        .execute_with_limits(ExecutionLimits::new(1_000_000), None)
        .unwrap_err();
    assert_eq!(err.message, "Call stack overflow");

    // 5. Arena cell budget exceeded
    let arena_prog = BytecodeProgram::compile(
        r#"
const frame = arena("frame", 1, false, true)
fn two_cells() {
    mut a = 1
    mut b = 2
    return a + b
}
arena_run(frame, two_cells)
"#,
    )
    .unwrap();
    assert!(arena_prog.compile_jit());
    let err = arena_prog.execute(10_000).unwrap_err();
    assert_eq!(err.message, "Region cell budget exceeded");
}

#[test]
fn jit_deref_mut_invalidates_cache_and_dynamic_programs_fallback_to_vm() {
    let program = BytecodeProgram::compile("2 + 3").unwrap();
    assert!(program.compile_jit());
    let mut edited = program.clone();
    edited.chunk.constants[0] = Value::Number(7.0);
    assert_eq!(program.execute(100).unwrap(), Value::Number(5.0));
    assert_eq!(edited.execute(100).unwrap(), Value::Number(7.0));

    let dynamic = BytecodeProgram::compile(r#"len(trim("  hello  "))"#).unwrap();
    assert!(!dynamic.compile_jit());
    assert_eq!(dynamic.execute(1000).unwrap(), Value::Number(5.0));

    let with_where = BytecodeProgram::compile(
        r#"
struct Pos { x: f64 where x > 0 }
let p = Pos({ x: 3.0 })
p.x
"#,
    )
    .unwrap();
    assert!(!with_where.compile_jit());
    assert_eq!(with_where.execute(1000).unwrap(), Value::Number(3.0));
}
