#![cfg(all(feature = "web-bridge", feature = "all-languages", feature = "rush"))]

use serde_json::Value;
use themoretheless_tokenizer::web_bridge::tokenization;

#[test]
fn native_bridge_matches_playground_cases() {
    let fixtures: Value =
        serde_json::from_str(include_str!("fixtures/playground-cases.json")).unwrap();
    for (language, fixture) in fixtures.as_object().unwrap() {
        let default_mode = if language == "json" {
            "strict"
        } else {
            fixture["modes"][0].as_str().unwrap_or("default")
        };
        for case in fixture["cases"].as_array().unwrap() {
            let name = case["name"].as_str().unwrap();
            let source = case["source"].as_str().unwrap();
            let mode = case["mode"].as_str().unwrap_or(default_mode);
            let layer = case["layer"].as_str().unwrap_or("semantic");
            let result: Value =
                serde_json::from_str(&tokenization(language, source, mode, layer)).unwrap();
            assert_eq!(result["language"], language.as_str(), "{language}/{name}");
            if let Some(valid) = case["expectValid"].as_bool() {
                assert_eq!(result["valid"], valid, "{language}/{name}");
            }
            let tokens = result["tokens"].as_array().unwrap();
            let rebuilt: String = tokens
                .iter()
                .map(|token| token["text"].as_str().unwrap())
                .collect();
            assert_eq!(rebuilt, source, "{language}/{name}");
            for kind in case["expectKinds"].as_array().into_iter().flatten() {
                assert!(
                    tokens.iter().any(|token| token["kind"] == *kind),
                    "{language}/{name}: missing {kind}"
                );
            }
            let diagnostics = result["diagnostics"].as_array().unwrap();
            if let Some(max) = case["maxDiagnostics"].as_u64() {
                assert!(
                    diagnostics.len() as u64 <= max,
                    "{language}/{name}: {diagnostics:?}"
                );
            }
            if let Some(min) = case["minTokens"].as_u64() {
                assert!(tokens.len() as u64 >= min, "{language}/{name}");
            }
            for code in case["expectDiagnostics"].as_array().into_iter().flatten() {
                assert!(
                    diagnostics.iter().any(|diag| diag["code"] == *code),
                    "{language}/{name}: missing {code}"
                );
            }
        }
    }
}
