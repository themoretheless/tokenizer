//! Direct comparison benchmark: Native Rust vs Rush Bytecode VM vs Rush AST Interpreter.
//! Run with: cargo bench --locked -p themoretheless-tokenizer-rush --bench rush_vs_rust
//! On Unix, set RUSH_BENCH_CPU_TIME=1 to exclude OS scheduler wait time.
use std::{hint::black_box, time::Instant};
use themoretheless_tokenizer_rush::{BytecodeProgram, CancellationToken, Program, Value};

#[cfg(unix)]
fn thread_cpu_time() -> std::time::Duration {
    let mut time = std::mem::MaybeUninit::<libc::timespec>::uninit();
    // SAFETY: `clock_gettime` initializes the entire `timespec` struct on success.
    assert_eq!(
        unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, time.as_mut_ptr()) },
        0
    );
    // SAFETY: verified above that `clock_gettime` returned 0.
    let time = unsafe { time.assume_init() };
    std::time::Duration::new(time.tv_sec as u64, time.tv_nsec as u32)
}

fn measure<T>(iterations: usize, mut f: impl FnMut() -> T) -> f64 {
    for _ in 0..5 {
        black_box(f());
    }
    let mut samples = Vec::with_capacity(7);
    #[cfg(unix)]
    let cpu_time = std::env::var_os("RUSH_BENCH_CPU_TIME").is_some();
    for _ in 0..7 {
        let start = Instant::now();
        #[cfg(unix)]
        let cpu_start = cpu_time.then(thread_cpu_time);
        for _ in 0..iterations {
            black_box(f());
        }
        let elapsed = start.elapsed();
        #[cfg(unix)]
        let elapsed = cpu_start.map_or(elapsed, |start| thread_cpu_time() - start);
        samples.push(elapsed.as_secs_f64() * 1e6 / iterations as f64);
    }
    samples.sort_by(f64::total_cmp);
    samples[3]
}

fn value_as_f64(value: &Value<'_>) -> f64 {
    match value {
        Value::Int(n) => *n as f64,
        Value::Number(x) => *x,
        other => panic!("Expected numeric benchmark output, got {other:?}"),
    }
}

#[inline(never)]
fn rust_fib(n: i64) -> i64 {
    if n <= 1 {
        return n;
    }
    rust_fib(n - 1) + rust_fib(n - 2)
}

#[inline(never)]
fn rust_branch_loop(limit: i64) -> f64 {
    let mut acc = 0.0_f64;
    for i in 0..limit {
        if i % 2 == 0 {
            acc += (i * 3) as f64;
        } else {
            acc -= i as f64;
        }
    }
    acc
}

#[inline(never)]
fn rust_math_locals(limit: i64) -> f64 {
    let mut acc = 1.0_f64;
    for i in 1..limit {
        let term = ((i * 3 + 7) % 17) as f64;
        acc = (acc * 1.01 + term) % 1000.0;
    }
    acc
}

#[inline(never)]
fn rust_lazy_pipeline(limit: u64) -> f64 {
    (0..limit)
        .map(|x| (x as f64) * 2.0)
        .filter(|x| *x % 3.0 == 0.0)
        .sum()
}

#[inline(never)]
fn rust_closures_upvalue(steps: usize, step: f64) -> f64 {
    let mut n = 0.0_f64;
    let mut next: Box<dyn FnMut() -> f64> = Box::new(move || {
        n += step;
        n
    });
    let mut total = 0.0_f64;
    for _ in 0..steps {
        total += next();
    }
    total
}

#[derive(Clone, Copy)]
struct RustParticle {
    pos: [f64; 3],
    weight: f64,
}

#[inline(never)]
fn rust_structs_vec3(steps: usize) -> f64 {
    let mut acc = 0.0_f64;
    for i in 0..steps {
        let x = i as f64 * 0.01;
        let p = RustParticle {
            pos: [x, x.sin(), x.cos()],
            weight: 1.5,
        };
        let dot = p.pos[0] * p.pos[0] + p.pos[1] * p.pos[1] + p.pos[2] * p.pos[2];
        acc += dot * p.weight;
    }
    acc
}

#[inline(never)]
fn rust_step_frame(cur: f64) -> f64 {
    let a = cur * 2.0;
    let b = a + 5.0;
    a + b
}

#[inline(never)]
fn rust_arena_scratch(frames: usize) -> f64 {
    let mut total = 0.0_f64;
    for i in 0..frames {
        total += rust_step_frame(black_box(i as f64));
    }
    total
}

struct BenchSpec<F> {
    name: &'static str,
    source: &'static str,
    budget: usize,
    rust_iters: usize,
    vm_iters: usize,
    ast_iters: usize,
    compile_iters: usize,
    native_fn: F,
}

fn bench_case<F: FnMut() -> f64>(spec: BenchSpec<F>) {
    let BenchSpec {
        name,
        source,
        budget,
        rust_iters,
        vm_iters,
        ast_iters,
        compile_iters,
        mut native_fn,
    } = spec;
    let cancel = CancellationToken::default();
    let ast = Program::compile(source).expect("AST compile succeeds");
    let vm = BytecodeProgram::compile(source).expect("bytecode compile succeeds");

    let expected = native_fn();
    let vm_val = value_as_f64(&vm.execute(budget).expect("VM execution succeeds"));
    let ast_val = value_as_f64(
        &ast.run(budget, &cancel, &[])
            .expect("AST execution succeeds"),
    );
    assert!(
        (expected - vm_val).abs() < 1e-9,
        "{name}: Rust={expected} vs VM={vm_val}"
    );
    assert!(
        (expected - ast_val).abs() < 1e-9,
        "{name}: Rust={expected} vs AST={ast_val}"
    );

    let rust_us = measure(rust_iters, native_fn);
    #[cfg(all(feature = "jit", not(target_arch = "wasm32")))]
    {
        assert!(
            vm.compile_jit(),
            "{name}: expected JIT compilation to succeed"
        );
        let jit_val = value_as_f64(&vm.execute(budget).expect("JIT execution succeeds"));
        assert!(
            (expected - jit_val).abs() < 1e-9,
            "{name}: Rust={expected} vs JIT={jit_val}"
        );
        let jit_iters = (rust_iters / 2).max(100);
        let jit_us = measure(jit_iters, || value_as_f64(&vm.execute(budget).unwrap()));
        let vm_us = measure(vm_iters, || value_as_f64(&vm.execute_vm(budget).unwrap()));
        let ast_us = measure(ast_iters, || {
            value_as_f64(&ast.run(budget, &cancel, &[]).unwrap())
        });
        let jit_compile_us = measure(compile_iters, || {
            let prog = BytecodeProgram::compile(black_box(source)).unwrap();
            assert!(prog.compile_jit());
            prog
        });
        let vm_compile_us = measure(compile_iters, || {
            BytecodeProgram::compile(black_box(source)).unwrap()
        });
        let ast_compile_us = measure(compile_iters, || {
            Program::compile(black_box(source)).unwrap()
        });

        println!(
            "{name}\t{rust_us:.4}\t{jit_us:.4}\t{vm_us:.3}\t{ast_us:.3}\t{:.2}x\t{:.1}x\t{:.1}x\t{jit_compile_us:.2}\t{vm_compile_us:.2}\t{ast_compile_us:.2}",
            jit_us / rust_us,
            vm_us / jit_us,
            vm_us / rust_us,
        );
        return;
    }

    #[cfg(not(all(feature = "jit", not(target_arch = "wasm32"))))]
    {
        let vm_us = measure(vm_iters, || value_as_f64(&vm.execute_vm(budget).unwrap()));
        let ast_us = measure(ast_iters, || {
            value_as_f64(&ast.run(budget, &cancel, &[]).unwrap())
        });

        let vm_compile_us = measure(compile_iters, || {
            BytecodeProgram::compile(black_box(source)).unwrap()
        });
        let ast_compile_us = measure(compile_iters, || {
            Program::compile(black_box(source)).unwrap()
        });

        println!(
            "{name}\t{rust_us:.4}\t{vm_us:.3}\t{ast_us:.3}\t{:.1}x\t{:.1}x\t{:.2}x\t{vm_compile_us:.2}\t{ast_compile_us:.2}",
            vm_us / rust_us,
            ast_us / rust_us,
            ast_us / vm_us,
        );
    }
}

fn main() {
    if cfg!(debug_assertions) {
        println!(
            "Note: running in debug profile. Run with: cargo bench --locked -p themoretheless-tokenizer-rush --bench rush_vs_rust"
        );
    }

    println!(
        "Rush vs Native Rust · {} {} · CPU_TIME={}",
        std::env::consts::OS,
        std::env::consts::ARCH,
        std::env::var_os("RUSH_BENCH_CPU_TIME").is_some(),
    );
    #[cfg(all(feature = "jit", not(target_arch = "wasm32")))]
    println!(
        "scenario\tRust (us)\tJIT (us)\tVM (us)\tAST (us)\tJIT/Rust\tVM/JIT\tVM/Rust\tJIT compile (us)\tVM compile (us)\tAST compile (us)"
    );
    #[cfg(not(all(feature = "jit", not(target_arch = "wasm32"))))]
    println!(
        "scenario\tRust (us)\tVM (us)\tAST (us)\tVM/Rust\tAST/Rust\tAST/VM\tVM compile (us)\tAST compile (us)"
    );

    bench_case(BenchSpec {
        name: "1. fib(18)",
        source: r#"
fn fib(n: int) -> int {
    if n <= 1 { return n }
    return fib(n - 1) + fib(n - 2)
}
fib(18)
"#,
        budget: 1_000_000,
        rust_iters: 2_000,
        vm_iters: 20,
        ast_iters: 10,
        compile_iters: 100,
        native_fn: || rust_fib(black_box(18)) as f64,
    });

    bench_case(BenchSpec {
        name: "2. branch_loop (2000 iters)",
        source: r#"
mut acc = 0
for i in range_iter(0, 2000) {
    if i % 2 == 0 { acc += i * 3 } else { acc -= i }
}
acc
"#,
        budget: 500_000,
        rust_iters: 20_000,
        vm_iters: 50,
        ast_iters: 20,
        compile_iters: 100,
        native_fn: || rust_branch_loop(black_box(2000)),
    });

    bench_case(BenchSpec {
        name: "3. math_locals (1000 iters)",
        source: r#"
mut acc = 1.0
for i in range_iter(1, 1000) {
    let term = (i * 3 + 7) % 17
    acc = (acc * 1.01 + term) % 1000.0
}
acc
"#,
        budget: 500_000,
        rust_iters: 5_000,
        vm_iters: 50,
        ast_iters: 20,
        compile_iters: 100,
        native_fn: || rust_math_locals(black_box(1000)),
    });

    bench_case(BenchSpec {
        name: "4. lazy_pipeline (2000 items)",
        source: r#"
range_iter(0, 2000) | map(x => x * 2) | filter(x => x % 3 == 0) | fold(0, (sum, x) => sum + x)
"#,
        budget: 500_000,
        rust_iters: 20_000,
        vm_iters: 50,
        ast_iters: 20,
        compile_iters: 100,
        native_fn: || rust_lazy_pipeline(black_box(2000)),
    });

    bench_case(BenchSpec {
        name: "5. closures_upvalue (1000 calls)",
        source: r#"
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
        budget: 500_000,
        rust_iters: 10_000,
        vm_iters: 50,
        ast_iters: 20,
        compile_iters: 100,
        native_fn: || rust_closures_upvalue(black_box(1000), black_box(3.0)),
    });

    bench_case(BenchSpec {
        name: "6. structs_vec3 (500 steps)",
        source: r#"
struct Particle { pos: vec3, weight: f64 }
mut acc = 0.0
for i in range_iter(0, 500) {
    let x = i * 0.01
    let p = Particle({ pos: vec3(x, sin(x), cos(x)), weight: 1.5 })
    acc += dot(p.pos, p.pos) * p.weight
}
acc
"#,
        budget: 500_000,
        rust_iters: 5_000,
        vm_iters: 40,
        ast_iters: 20,
        compile_iters: 100,
        native_fn: || rust_structs_vec3(black_box(500)),
    });

    bench_case(BenchSpec {
        name: "7. arena_scratch (500 frames)",
        source: r#"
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
        budget: 500_000,
        rust_iters: 20_000,
        vm_iters: 40,
        ast_iters: 20,
        compile_iters: 100,
        native_fn: || rust_arena_scratch(black_box(500)),
    });
}
