#![cfg(feature = "all-languages")]

use std::borrow::Cow;

use themoretheless_tokenizer::{
    HostAnalysisOptions, HostTokenization, InputLimits, TokenLayer, builtin_registry,
};

fn check(source: &str, result: &HostTokenization, context: &str) {
    assert!(
        result.tokens.len() <= 6,
        "{context}: {} tokens",
        result.tokens.len()
    );
    assert!(
        result.diagnostics.len() <= 4,
        "{context}: {} diagnostics",
        result.diagnostics.len()
    );
    let rebuilt: String = result
        .tokens
        .iter()
        .map(|token| {
            source
                .get(token.span.start..token.span.end)
                .unwrap_or_else(|| {
                    panic!(
                        "{context}: invalid span {}..{}",
                        token.span.start, token.span.end
                    )
                })
        })
        .collect();
    assert_eq!(rebuilt, source, "{context}");
}

#[test]
fn every_registered_engine_caps_tokens_and_keeps_a_lossless_cover() {
    // Dense in both families: bare words for the lexer engines and `<p>` tags
    // for the markup engines, so HTML/XML cannot pass with one text token.
    let source = "a b <p>c</p> d\n".repeat(40);
    for engine in builtin_registry().iter() {
        let language = engine.descriptor().language.as_str();
        let opts = HostAnalysisOptions {
            dialect: Cow::Borrowed(engine.descriptor().default_dialect.as_str()),
            limits: InputLimits::conservative().max_tokens(5).max_diagnostics(3),
        };
        let layered = engine
            .tokenize_layer(&source, &opts, TokenLayer::Syntax)
            .unwrap_or_else(|error| panic!("{language}/layer: {error}"));
        check(&source, &layered, &format!("{language}/layer"));

        let raw = engine
            .lex(&source, &opts)
            .unwrap_or_else(|error| panic!("{language}/lex: {error}"));
        check(&source, &raw, &format!("{language}/lex"));

        let semantic = engine
            .semantic_tokens(&source, &opts)
            .unwrap_or_else(|error| panic!("{language}/semantic: {error}"));
        check(&source, &semantic, &format!("{language}/semantic"));

        let diagnostics = engine
            .diagnose(&source, &opts)
            .unwrap_or_else(|error| panic!("{language}/diagnose: {error}"));
        assert!(
            diagnostics.len() <= 4,
            "{language}/diagnose: {} diagnostics",
            diagnostics.len()
        );
    }
}

#[test]
fn fullkit_diagnose_respects_the_diagnostic_budget() {
    let engine = builtin_registry().get_str("go").expect("go engine");
    let opts = HostAnalysisOptions {
        dialect: Cow::Borrowed(engine.descriptor().default_dialect.as_str()),
        limits: InputLimits::conservative().max_diagnostics(3),
    };
    // One `stray-delimiter` per closer, so the raw method would return 600.
    let diagnostics = engine.diagnose(&")".repeat(600), &opts).unwrap();
    assert!(
        diagnostics.len() <= 4,
        "diagnose returned {} diagnostics",
        diagnostics.len()
    );
    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == "too-many-diagnostics"),
        "{:?}",
        diagnostics
            .iter()
            .map(|d| d.code.as_ref())
            .collect::<Vec<_>>()
    );
}
