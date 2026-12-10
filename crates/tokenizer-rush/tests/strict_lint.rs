use themoretheless_tokenizer_rush::{ModelProgram, Program, analyze};

#[test]
fn strict_compile_tolerates_non_fatal_lints() {
    let source = "fn f() { return 1\n    42 }\nlet x = f()\n";
    let analyzed = analyze(source);
    assert!(analyzed.is_valid(), "{:?}", analyzed.diagnostics);
    assert!(
        analyzed
            .diagnostics
            .iter()
            .any(|d| d.code == "unreachable-statement"),
        "{:?}",
        analyzed.diagnostics
    );
    assert!(Program::compile_strict(source).is_ok());
}

#[test]
fn model_compile_tolerates_non_fatal_lints() {
    let source = "param n = 1; fn f()->number { return 1\n42 }; show f()";
    let analyzed = analyze(source);
    assert!(
        analyzed
            .diagnostics
            .iter()
            .any(|d| d.code == "unreachable-statement"),
        "{:?}",
        analyzed.diagnostics
    );
    assert!(ModelProgram::compile(source).is_ok());
}
