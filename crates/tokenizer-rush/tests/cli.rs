use std::process::Command;

#[cfg(feature = "vm")]
#[test]
fn default_file_runner_executes_scalar_bytecode() {
    use themoretheless_tokenizer_rush::{CancellationToken, ExecutionLimits, Program, Value};

    let source = "mut sum = 0
for i in range_iter(0, 2000) {
    if i < 1000 { let sum = 99; sum } else { sum += i }
}
sum";
    let program = Program::compile(source).unwrap();
    let bytecode = program
        .scalar_bytecode()
        .expect("eligible standalone script");
    let limits = ExecutionLimits::new(1_000_000);
    let cancel = CancellationToken::default();
    let interpreted = program.run(limits.steps, &cancel, &[]).unwrap();
    let compiled = bytecode.execute_with_limits(limits, Some(&cancel)).unwrap();
    assert!(matches!(interpreted, Value::Number(1_499_500.0)));
    assert!(matches!(compiled, Value::Number(1_499_500.0)));

    let path = std::env::temp_dir().join(format!("rush-cli-bytecode-{}.r", std::process::id()));
    std::fs::write(&path, source).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_rush"))
        .arg(&path)
        .output()
        .unwrap();
    let explicit_limits = Command::new(env!("CARGO_BIN_EXE_rush"))
        .arg(&path)
        .args(["--steps", "1000000"])
        .output()
        .unwrap();
    std::fs::remove_file(&path).unwrap();
    for output in [&output, &explicit_limits] {
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    assert_eq!(output.stdout, explicit_limits.stdout);

    cancel.cancel();
    assert_eq!(
        bytecode
            .execute_with_limits(limits, Some(&cancel))
            .unwrap_err()
            .message,
        "Execution cancelled"
    );
}

#[cfg(feature = "vm")]
#[test]
fn automatic_bytecode_leaves_interpreter_specific_semantics_to_the_interpreter() {
    use themoretheless_tokenizer_rush::Program;

    for source in [
        "import sys; sys.args()",
        "try { Ok(3) }",
        "async fn job() { return 3 }; job()",
        "region scratch (3) { 42 }",
        "mut x = 1.0; x = 2i; x",
        "let x: int = 3; x",
        "radius + 1",
        "fn recursive(n: number) -> number { return recursive(n - 1) }; recursive(2)",
        "fn read() -> number { return external }; read()",
        "fn identity(n: number) -> number { return n }; identity(2i)",
    ] {
        let program = Program::compile(source).unwrap_or_else(|err| panic!("{source}: {err:?}"));
        assert!(program.scalar_bytecode().is_none(), "{source}");
    }
}

#[cfg(feature = "vm")]
#[test]
fn default_file_runner_calls_scalar_functions_inside_loops() {
    use themoretheless_tokenizer_rush::{CancellationToken, Program, Value};

    let source = "fn square(x: number) -> number { return x * x }
fn term(x: number) -> number {
    if x < 10 { return square(x) }
    return square(x) + 1
}

mut sum = 0
for i in range_iter(0, 100) { sum += term(i) }
sum";
    let program = Program::compile(source).unwrap();
    let bytecode = program
        .scalar_bytecode()
        .expect("eligible scalar functions");
    let expected = program
        .run(1_000_000, &CancellationToken::default(), &[])
        .unwrap();
    assert_eq!(expected, Value::Number(328_440.0));
    assert_eq!(bytecode.execute(1_000_000).unwrap(), expected);

    let path = std::env::temp_dir().join(format!(
        "rush-cli-bytecode-functions-{}.r",
        std::process::id()
    ));
    std::fs::write(&path, source).unwrap();
    let run = |options: &[&str]| {
        let output = Command::new(env!("CARGO_BIN_EXE_rush"))
            .arg(&path)
            .args(options)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        output.stdout
    };
    assert_eq!(run(&[]), run(&["--steps", "1000000"]));
    std::fs::remove_file(&path).unwrap();
}

#[cfg(feature = "vm")]
#[test]
fn automatic_bytecode_uses_inferred_scalar_function_contracts() {
    use themoretheless_tokenizer_rush::{Program, Value};

    let program = Program::compile("fn next(x) { return x + 1 }; next(5)").unwrap();
    let bytecode = program
        .scalar_bytecode()
        .expect("fully inferred scalar function");
    assert_eq!(bytecode.execute(1000).unwrap(), Value::Number(6.0));
}

#[test]
fn file_runner_exports_parameterized_flower_and_reports_errors() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/examples/scripts/flower.r");
    let output = Command::new(env!("CARGO_BIN_EXE_rush"))
        .args([path, "radius=30", "petals=6", "time=0"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stdout).starts_with("<svg"));
    let output = Command::new(env!("CARGO_BIN_EXE_rush"))
        .arg(path)
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("Unknown name: radius"));
}

#[test]
fn check_mode_validates_without_running_and_reports_source_location() {
    let path = std::env::temp_dir().join(format!("rush-check-{}.r", std::process::id()));
    std::fs::write(&path, "while true {}\nsin(1,2)\n").unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_rush"))
        .arg("--check")
        .arg(&path)
        .output()
        .unwrap();
    assert!(!output.status.success());
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(error.contains(":2:1: argument-count"), "{error}");
    assert!(error.contains("sin(1,2)\n^"));
    std::fs::write(&path, "while true {}\n").unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_rush"))
        .arg("--check")
        .arg(&path)
        .output()
        .unwrap();
    assert!(output.status.success());
    std::fs::remove_file(path).unwrap();
}

#[test]
fn file_modules_work_in_run_and_check_modes() {
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/examples/scripts/");
    let source = format!("{root}modular-flower.r");
    let module = format!("curves={root}curves.r");
    for check in [false, true] {
        let mut command = Command::new(env!("CARGO_BIN_EXE_rush"));
        if check {
            command.arg("--check");
        }
        let output = command
            .args([&source, "--module", &module])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(String::from_utf8_lossy(&output.stdout).contains(if check {
            "checks passed"
        } else {
            "<svg"
        }));
    }
}

#[test]
fn suite_reports_all_files_and_fails_on_empty_or_failed_suite() {
    let root = std::env::temp_dir().join(format!("rush-suite-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let run = || {
        Command::new(env!("CARGO_BIN_EXE_rush"))
            .arg("--test")
            .arg(&root)
            .output()
            .unwrap()
    };
    assert!(!run().status.success());
    std::fs::write(root.join("a-test.r"), "assert(false, 'expected failure')").unwrap();
    std::fs::write(root.join("b_test.r"), "assert(true)").unwrap();
    std::fs::write(root.join("ignored.r"), "assert(false)").unwrap();
    let output = run();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stdout).contains("1 passed; 1 failed"));
    assert!(String::from_utf8_lossy(&output.stderr).contains("expected failure"));
    std::fs::write(root.join("a-test.r"), "assert(true)").unwrap();
    let output = run();
    assert!(output.status.success());
    assert!(String::from_utf8_lossy(&output.stdout).contains("2 passed; 0 failed"));
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn formatting_prints_without_executing_or_overwriting_and_supports_check_mode() {
    let path = std::env::temp_dir().join(format!("rush-format-{}.r", std::process::id()));
    let source = "while true {} // not executed\n";
    std::fs::write(&path, source).unwrap();
    let run = |flag: &str| {
        Command::new(env!("CARGO_BIN_EXE_rush"))
            .arg(flag)
            .arg(&path)
            .output()
            .unwrap()
    };
    let output = run("--fmt");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(std::fs::read_to_string(&path).unwrap(), source);
    assert!(!run("--fmt-check").status.success());
    std::fs::write(&path, output.stdout).unwrap();
    assert!(run("--fmt-check").status.success());
    std::fs::write(&path, "fn bad(").unwrap();
    let failed = run("--fmt");
    assert!(!failed.status.success());
    assert!(failed.stdout.is_empty());
    assert!(String::from_utf8_lossy(&failed.stderr).contains(":1:"));
    std::fs::remove_file(path).unwrap();
}

#[test]
fn file_runner_accepts_explicit_step_and_depth_limits() {
    let path = std::env::temp_dir().join(format!("rush-limits-{}.r", std::process::id()));
    std::fs::write(
        &path,
        "fn count(n) { if n == 0 { return 0 }; return count(n-1) }; count(4)",
    )
    .unwrap();
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_rush"))
            .arg(&path)
            .args(args)
            .output()
            .unwrap()
    };
    assert!(run(&["--steps", "1000", "--depth", "64"]).status.success());
    for args in [vec!["--steps", "0"], vec!["--depth", "2"]] {
        let output = run(&args);
        assert!(!output.status.success());
        let message = String::from_utf8_lossy(&output.stderr);
        assert!(message.contains("Execution limit exceeded"), "{message}");
        assert!(message.contains(":1:"), "{message}");
        assert!(output.stdout.is_empty());
    }
    for args in [
        vec!["--depth", "65"],
        vec!["--steps", "-1"],
        vec!["--steps", "1.5"],
        vec!["--depth"],
        vec!["--steps", "3", "--steps", "4"],
        vec!["--unknown"],
    ] {
        assert!(!run(&args).status.success(), "{args:?}");
    }
    let output = Command::new(env!("CARGO_BIN_EXE_rush"))
        .arg("--check")
        .arg(&path)
        .args(["--steps", "10"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("not used by --check"));
    std::fs::remove_file(path).unwrap();
}

#[test]
fn test_runner_forwards_limits_to_each_script() {
    let directory = std::env::temp_dir().join(format!("rush-suite-limits-{}", std::process::id()));
    std::fs::create_dir_all(&directory).unwrap();
    let file = directory.join("value-test.r");
    std::fs::write(&file, "1 + 2").unwrap();
    for (steps, success) in [("0", false), ("100", true)] {
        let output = Command::new(env!("CARGO_BIN_EXE_rush"))
            .arg("--test")
            .arg(&directory)
            .args(["--steps", steps, "--depth", "64"])
            .output()
            .unwrap();
        assert_eq!(
            output.status.success(),
            success,
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            String::from_utf8_lossy(&output.stdout).contains(if success {
                "1 passed; 0 failed"
            } else {
                "0 passed; 1 failed"
            })
        );
    }
    std::fs::remove_file(file).unwrap();
    std::fs::remove_dir(directory).unwrap();
}

#[test]
fn data_limits_apply_to_files_and_test_suites() {
    let directory = std::env::temp_dir().join(format!("rush-data-limits-{}", std::process::id()));
    std::fs::create_dir_all(&directory).unwrap();
    let path = directory.join("data-test.r");
    std::fs::write(&path, "[\"é\", \"é\" + \"é\"]").unwrap();
    for suite in [false, true] {
        for (items, bytes, success, message) in [
            ("2", "4", true, ""),
            ("1", "4", false, "Collection item limit exceeded"),
            ("2", "3", false, "String byte limit exceeded"),
        ] {
            let mut command = std::process::Command::new(env!("CARGO_BIN_EXE_rush"));
            if suite {
                command.arg("--test").arg(&directory);
            } else {
                command.arg(&path);
            }
            let output = command
                .args(["--items", items, "--string-bytes", bytes])
                .output()
                .unwrap();
            assert_eq!(output.status.success(), success, "{output:?}");
            if !success {
                let combined = format!(
                    "{}{}",
                    String::from_utf8_lossy(&output.stdout),
                    String::from_utf8_lossy(&output.stderr)
                );
                assert!(combined.contains(message), "{combined}");
            }
        }
    }
    for option in ["--items", "--string-bytes"] {
        for tail in [
            vec![option],
            vec![option, "-1"],
            vec![option, "2", option, "3"],
        ] {
            assert!(
                !std::process::Command::new(env!("CARGO_BIN_EXE_rush"))
                    .arg(&path)
                    .args(tail)
                    .output()
                    .unwrap()
                    .status
                    .success()
            );
        }
        let output = std::process::Command::new(env!("CARGO_BIN_EXE_rush"))
            .arg("--check")
            .arg(&path)
            .args([option, "2"])
            .output()
            .unwrap();
        assert!(!output.status.success());
        assert!(String::from_utf8_lossy(&output.stderr).contains("not used by --check"));
    }
    std::fs::remove_dir_all(directory).unwrap();
}

#[cfg(unix)]
#[test]
fn closed_output_reports_io_error_without_panicking() {
    use std::os::{fd::OwnedFd, unix::net::UnixStream};
    let path = std::env::temp_dir().join(format!("rush-output-error-{}.r", std::process::id()));
    std::fs::write(&path, "polygon([vec2(0,0),vec2(1,0),vec2(0,1)])").unwrap();
    let (writer, reader) = UnixStream::pair().unwrap();
    // Shutdown also affects descriptors briefly inherited by concurrent child launches.
    reader.shutdown(std::net::Shutdown::Both).unwrap();
    drop(reader);
    let fd: OwnedFd = writer.into();
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_rush"))
        .arg(&path)
        .stdout(std::process::Stdio::from(fd))
        .output()
        .unwrap();
    assert!(!output.status.success());
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(
        error.contains("Cannot flush output") || error.contains("Cannot write output"),
        "{error}"
    );
    assert!(!error.contains("panicked"), "{error}");
    std::fs::remove_file(path).unwrap();
}
#[test]
fn strict_check_requires_a_complete_function_contract() {
    let path = std::env::temp_dir().join(format!("rush-strict-{}.r", std::process::id()));
    std::fs::write(&path, "fn identity(x){return x}").unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_rush"))
        .args(["--check", path.to_str().unwrap(), "--strict"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("dynamic-contract"));
    std::fs::write(&path, "fn next(n){return n+1}").unwrap();
    assert!(
        Command::new(env!("CARGO_BIN_EXE_rush"))
            .args(["--check", path.to_str().unwrap(), "--strict"])
            .output()
            .unwrap()
            .status
            .success()
    );
    std::fs::remove_file(path).unwrap();
}

#[test]
fn model_mode_evaluates_forward_dependencies_and_updates_parameters() {
    let path = std::env::temp_dir().join(format!("rush-model-{}.r", std::process::id()));
    std::fs::write(&path, "node answer = n * 3; param n = 2; show answer").unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_rush"))
        .arg("--model")
        .arg(&path)
        .arg("n=4")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).trim(),
        "Number(12.0)"
    );
    let output = Command::new(env!("CARGO_BIN_EXE_rush"))
        .arg("--model")
        .arg(&path)
        .arg("missing=4")
        .output()
        .unwrap();
    assert!(!output.status.success());
    std::fs::remove_file(path).unwrap();
}

#[cfg(unix)]
#[test]
fn sys_cli_reads_stdin_and_script_args_without_debug_output() {
    use std::io::Write;
    let path = std::env::temp_dir().join(format!("rush-sys-io-{}.r", std::process::id()));
    std::fs::write(&path, "import sys; fn main()->Result[bool,str] { assert(sys.args() == ['hello world']); let input = sys.input()?; sys.out(input)?; sys.err('diagnostic')?; return Ok(true) }; main()").unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_rush"))
        .arg(&path)
        .args(["--quiet", "--", "hello world"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"from stdin")
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(output.stdout, b"from stdin");
    assert_eq!(output.stderr, b"diagnostic");
    std::fs::remove_file(path).unwrap();
}
#[cfg(unix)]
#[test]
fn sys_cli_sigint_cancels_and_reaps_the_child_process() {
    use std::{
        thread,
        time::{Duration, Instant},
    };
    let path = std::env::temp_dir().join(format!("rush-sys-signal-{}.r", std::process::id()));
    let pidfile = path.with_extension("pid");
    std::fs::write(
        &path,
        format!(
            "import sys; sys.run('/bin/sh', ['-c', \"echo $$ > '{}'; sleep 20 & wait\"], '')",
            pidfile.display()
        ),
    )
    .unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_rush"))
        .arg(&path)
        .arg("--quiet")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let start = Instant::now();
    let pid: i32 = loop {
        if let Ok(content) = std::fs::read_to_string(&pidfile)
            && let Ok(parsed) = content.trim().parse::<i32>()
        {
            break parsed;
        }
        if start.elapsed() > Duration::from_secs(5) {
            let _ = child.kill();
            let _ = child.wait();
            panic!("sys process did not start or write pidfile");
        }
        thread::sleep(Duration::from_millis(10));
    };
    unsafe {
        libc::kill(child.id() as i32, libc::SIGINT);
    }
    let start = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if start.elapsed() > Duration::from_secs(2) {
            let _ = child.kill();
            let _ = child.wait();
            panic!("SIGINT did not cancel promptly");
        }
        thread::sleep(Duration::from_millis(10));
    };
    assert_eq!(status.code(), Some(130));
    assert_eq!(unsafe { libc::kill(pid, 0) }, -1, "child was not reaped");
    std::fs::remove_file(path).unwrap();
    std::fs::remove_file(pidfile).unwrap();
}
#[test]
fn sys_cli_check_rejects_dead_branch_contract_error_and_err_result_fails() {
    let path = std::env::temp_dir().join(format!("rush-sys-check-{}.r", std::process::id()));
    std::fs::write(&path, "import sys; if false { sys.run(123, [], '') }").unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_rush"))
        .arg("--check")
        .arg(&path)
        .output()
        .unwrap();
    assert!(!output.status.success());
    std::fs::write(&path, "import sys; sys.read('/rush-file-does-not-exist')").unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_rush"))
        .arg(&path)
        .arg("--quiet")
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("Script returned Err"));
    std::fs::remove_file(path).unwrap();
}

#[cfg(unix)]
#[test]
fn sys_stdout_backpressure_respects_the_timeout() {
    use std::{
        thread,
        time::{Duration, Instant},
    };
    let path = std::env::temp_dir().join(format!("rush-sys-backpressure-{}.r", std::process::id()));
    let data = path.with_extension("txt");
    std::fs::write(&data, vec![b'x'; 262_144]).unwrap();
    std::fs::write(&path, format!("import sys; fn main()->Result[bool,str] {{ let data = sys.read('{}')?; return sys.out(data) }}; main()", data.display())).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_rush"))
        .arg(&path)
        .args(["--quiet", "--process-timeout-ms", "50"])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let start = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if start.elapsed() > Duration::from_secs(3) {
            let _ = child.kill();
            let _ = child.wait();
            panic!("stdout backpressure ignored timeout");
        }
        thread::sleep(Duration::from_millis(10));
    };
    assert_eq!(status.code(), Some(1));
    std::fs::remove_file(path).unwrap();
    std::fs::remove_file(data).unwrap();
}

#[test]
fn region_report_prints_stats_and_budget_suggestions() {
    let path = std::env::temp_dir().join(format!("rush-regions-{}.r", std::process::id()));
    std::fs::write(
        &path,
        "mut keep = 0\n\
         for i in range_iter(0, 5) { region scratch { mut a = i; mut b = a; keep += b } }\n\
         mut g = () => 0\n\
         region lift { mut n = 7; g = () => n }\n\
         keep\n",
    )
    .unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_rush"))
        .arg(&path)
        .arg("--region-report")
        .output()
        .unwrap();
    std::fs::remove_file(path).unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{stderr}");
    assert!(
        stderr.contains("region scratch: 5 entries, 10 cells"),
        "{stderr}"
    );
    assert!(stderr.contains("peak 2 live"), "{stderr}");
    assert!(
        stderr.contains("suggested budget 4 -> region scratch (4)"),
        "{stderr}"
    );
    assert!(
        stderr.contains("region lift: 1 cells escaped via promotion"),
        "{stderr}"
    );
}

#[test]
fn cli_repl_mode_evaluates_expressions_and_exits() {
    use std::io::Write;
    use std::process::Stdio;

    let mut child = Command::new(env!("CARGO_BIN_EXE_rush"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();

    {
        let stdin = child.stdin.as_mut().unwrap();
        stdin.write_all(b"10 + 25\nexit\n").unwrap();
    }

    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("Rush Interactive Shell"), "{stdout}");
    assert!(stdout.contains("35"), "{stdout}");
}

#[test]
fn cli_repl_flag_and_help() {
    use std::io::Write;
    use std::process::Stdio;

    let mut child = Command::new(env!("CARGO_BIN_EXE_rush"))
        .arg("--repl")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();

    {
        let stdin = child.stdin.as_mut().unwrap();
        stdin.write_all(b"let answer = 42\nanswer\nexit\n").unwrap();
    }

    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("42"), "{stdout}");

    let help_output = Command::new(env!("CARGO_BIN_EXE_rush"))
        .arg("--help")
        .output()
        .unwrap();
    assert!(help_output.status.success());
    let help_stdout = String::from_utf8_lossy(&help_output.stdout);
    assert!(help_stdout.contains("--repl"), "{help_stdout}");
    assert!(help_stdout.contains("--no-vm"), "{help_stdout}");
}

#[test]
fn cli_no_vm_flag_forces_ast_interpreter_before_and_after_script() {
    let source = "mut sum = 0\nfor i in range_iter(0, 100) { sum += i }\nsum";
    let path = std::env::temp_dir().join(format!("rush-cli-no-vm-{}.r", std::process::id()));
    std::fs::write(&path, source).unwrap();

    let default_out = Command::new(env!("CARGO_BIN_EXE_rush"))
        .arg(&path)
        .output()
        .unwrap();
    let before_out = Command::new(env!("CARGO_BIN_EXE_rush"))
        .args(["--no-vm"])
        .arg(&path)
        .output()
        .unwrap();
    let after_out = Command::new(env!("CARGO_BIN_EXE_rush"))
        .arg(&path)
        .arg("--no-vm")
        .output()
        .unwrap();
    let quiet_out = Command::new(env!("CARGO_BIN_EXE_rush"))
        .args(["--quiet", "--no-vm"])
        .arg(&path)
        .output()
        .unwrap();
    let dup_out = Command::new(env!("CARGO_BIN_EXE_rush"))
        .arg("--no-vm")
        .arg(&path)
        .arg("--no-vm")
        .output()
        .unwrap();
    std::fs::remove_file(&path).unwrap();

    for out in [&default_out, &before_out, &after_out, &quiet_out] {
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    assert_eq!(default_out.stdout, before_out.stdout);
    assert_eq!(default_out.stdout, after_out.stdout);
    assert!(quiet_out.stdout.is_empty());

    assert!(!dup_out.status.success());
    let dup_err = String::from_utf8_lossy(&dup_out.stderr);
    assert!(dup_err.contains("Duplicate option: --no-vm"), "{dup_err}");
}

#[test]
fn execution_limits_without_vm_toggles_run_auto_and_rejects_direct_vm() {
    use themoretheless_tokenizer_rush::{CancellationToken, ExecutionLimits, Program, Value};

    let default_limits = ExecutionLimits::new(100_000);
    assert!(default_limits.use_vm);
    let no_vm_limits = default_limits.without_vm();
    assert!(!no_vm_limits.use_vm);
    assert!(no_vm_limits.with_vm(true).use_vm);

    let source = "mut sum = 0\nfor i in range_iter(0, 100) { sum += i }\nsum";
    let prog = Program::compile(source).unwrap();
    let token = CancellationToken::default();
    assert_eq!(
        prog.run_auto(default_limits, &token).unwrap(),
        Value::Number(4950.0)
    );
    assert_eq!(
        prog.run_auto(no_vm_limits, &token).unwrap(),
        Value::Number(4950.0)
    );

    #[cfg(feature = "vm")]
    {
        use themoretheless_tokenizer_rush::evaluate_bytecode;

        let bc = prog.scalar_bytecode().unwrap();
        let err = bc
            .execute_with_limits(no_vm_limits, Some(&token))
            .unwrap_err();
        assert!(
            err.message.contains("Bytecode VM execution is disabled"),
            "{}",
            err.message
        );

        let host_prog = Program::compile("fn apply(f) { return f(3) }").unwrap();
        let mut instance = host_prog
            .instantiate(default_limits, &token, &[], &[], &[], &[])
            .unwrap();
        let Value::BytecodeFunction(closure) = evaluate_bytecode("x => x + 1", 1000).unwrap()
        else {
            panic!("expected bytecode closure");
        };
        let call_err = instance
            .call("apply", &[Value::BytecodeFunction(closure)], no_vm_limits)
            .unwrap_err();
        assert!(
            call_err
                .message
                .contains("Bytecode VM execution is disabled"),
            "{}",
            call_err.message
        );
    }
}

#[test]
fn check_reports_non_fatal_lints_once_and_still_passes() {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let lint = std::env::temp_dir().join(format!("rush-cli-lint-{stamp}.r"));
    std::fs::write(
        &lint,
        "fn leak(x) { mut out = x\nregion r { mut tmp = x\nout = tmp }\nreturn out }\n1\n",
    )
    .unwrap();
    let fatal = std::env::temp_dir().join(format!("rush-cli-fatal-{stamp}.r"));
    std::fs::write(&fatal, "let a = undefinedname\n1\n").unwrap();
    let lint_output = Command::new(env!("CARGO_BIN_EXE_rush"))
        .arg("--check")
        .arg(&lint)
        .output()
        .unwrap();
    let fatal_output = Command::new(env!("CARGO_BIN_EXE_rush"))
        .arg("--check")
        .arg(&fatal)
        .output()
        .unwrap();
    std::fs::remove_file(&lint).unwrap();
    std::fs::remove_file(&fatal).unwrap();
    let reported = format!(
        "{}{}",
        String::from_utf8_lossy(&lint_output.stdout),
        String::from_utf8_lossy(&lint_output.stderr)
    );
    assert!(lint_output.status.success(), "{reported}");
    assert_eq!(reported.matches("region-escape:").count(), 1, "{reported}");
    assert!(reported.contains("checks passed"), "{reported}");
    let fatal_report = format!(
        "{}{}",
        String::from_utf8_lossy(&fatal_output.stdout),
        String::from_utf8_lossy(&fatal_output.stderr)
    );
    assert!(!fatal_output.status.success(), "{fatal_report}");
    assert!(fatal_report.contains("unknown-name"), "{fatal_report}");
}
