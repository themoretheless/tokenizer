use mica::{TokenKind, lex};

fn assert_lossless(src: &str) {
    let res = lex(src);
    let mut rebuilt = String::new();
    let mut expected_start = 0;
    for tok in &res.tokens {
        assert_eq!(
            tok.span.start, expected_start,
            "gap or overlap before token {:?} in {:?}",
            tok, src
        );
        assert!(
            tok.span.end > tok.span.start,
            "empty token {:?} in {:?}",
            tok,
            src
        );
        let slice = tok.span.slice(src).expect("valid UTF-8 slice");
        rebuilt.push_str(slice);
        expected_start = tok.span.end;
    }
    assert_eq!(expected_start, src.len(), "did not reach EOF for {:?}", src);
    assert_eq!(rebuilt, src, "lossless reconstruction failed");
}

#[test]
fn lossless_invariant_across_valid_and_malformed_inputs() {
    let cases = [
        "",
        "   \t\r\n  ",
        "# hash comment\n// slash comment\n/* block comment */\nkey: 123\n",
        r#"{"city": "Москва", "emoji": "\uD83D\uDE00", "n": -1.25e+3}"#,
        r#"url: https://api.example.com/v1/docs#auth // trailing comment"#,
        r#"msg: "hi {user} and ${other} and {} and {\"a\": 1}""#,
        "created_at: 2026-12-15T18:30:00Z\ndate: 2026-12-15\npayload: b64\"SGVsbG8=\"\nraw: hex\"dead_beef\"\n",
        "timeout: 500ms\nlimit: 2GiB\nratio: 0xFF\nbits: 0b1010_0101\noct: 0o755\n",
        "raw: r\"a\\b\\n\"\nml: \"\"\"\n  hello {name}\n  \"\"\"",
        "@type User(id: int, name: text)\n---\nuser: *default\n",
        // Malformed / adversarial inputs
        "\"unterminated",
        "\"bad \\q \\u12 \\u{FFFFFF} escape\"",
        "\"unterminated { 1 + 2",
        "/* unclosed comment",
        "0x 1e+ @@@ \u{2603}",
        "r\"\"\"unclosed raw",
        "b64\"unclosed",
    ];
    for case in cases {
        assert_lossless(case);
    }
}

#[test]
fn lexes_urls_timestamps_bytes_docsep_and_interpolation() {
    let src = concat!(
        "url: https://example.com/a#frag\n",
        "ts: 2026-12-15T18:30:00+04:00\n",
        "sig: b64\"AQID\"\n",
        "msg: \"hi {user}!\"\n",
        "---\n",
        "ok: true\n"
    );
    let res = lex(src);
    assert!(res.diagnostics.is_empty(), "diags: {:?}", res.diagnostics);
    assert_lossless(src);
    // URL `//` must NOT become a LineComment!
    assert!(
        !res.tokens.iter().any(|t| t.kind == TokenKind::LineComment),
        "URL was wrongly split into LineComment"
    );
    assert!(res.tokens.iter().any(|t| t.kind == TokenKind::Timestamp));
    assert!(res.tokens.iter().any(|t| t.kind == TokenKind::Bytes));
    assert!(res.tokens.iter().any(|t| t.kind == TokenKind::DocSep));
    assert!(res.tokens.iter().any(|t| t.kind == TokenKind::StringStart));
    assert!(res.tokens.iter().any(|t| t.kind == TokenKind::InterpStart));
}

#[test]
fn does_not_treat_json_braces_as_interpolation() {
    let src = r#"{"empty": "{}", "escaped": "{\"a\": 1}", "num": "{0}"}"#;
    let res = lex(src);
    assert!(res.diagnostics.is_empty());
    assert!(!res.tokens.iter().any(|t| t.kind == TokenKind::InterpStart));
}

#[test]
fn does_not_confuse_unit_suffix_with_identifier() {
    let src = "a: 10ms, b: 10max";
    let res = lex(src);
    assert_lossless(src);
    let durs: Vec<_> = res
        .tokens
        .iter()
        .filter(|t| t.kind == TokenKind::Duration)
        .map(|t| t.text(src))
        .collect();
    assert_eq!(durs, vec!["10ms"]);
}

#[test]
fn swar_strings_preserve_multibyte_utf8_across_boundaries() {
    for len in 0..=24 {
        let pad = "a".repeat(len);
        for ch in ["é", "€", "😀"] {
            let plain = format!("\"{pad}{ch}\"");
            let escaped = format!("\"\\n{pad}{ch}\"");
            let interp_after = format!("\"${{x}}{pad}{ch}\"");
            let interp_before = format!("\"{pad}{ch}${{x}}\"");
            let raw_single = format!("r\"{pad}{ch}\"");
            let raw_multi = format!("r\"\"\"{pad}{ch}\"\"\"");
            let multi = format!("\"\"\"{pad}{ch}\"\"\"");
            let unterminated_plain = format!("\"{pad}{ch}");
            let unterminated_raw = format!("r\"{pad}{ch}");

            for (src, expected_kind) in [
                (&plain, TokenKind::String),
                (&escaped, TokenKind::String),
                (&raw_single, TokenKind::RawString),
                (&raw_multi, TokenKind::RawMultilineString),
                (&multi, TokenKind::MultilineString),
                (&unterminated_plain, TokenKind::String),
                (&unterminated_raw, TokenKind::RawString),
            ] {
                assert_lossless(src);
                let res = lex(src);
                assert_eq!(
                    res.tokens.iter().map(|t| t.kind).collect::<Vec<_>>(),
                    vec![expected_kind],
                    "unexpected kinds for {src:?}"
                );
            }

            for src in [&interp_after, &interp_before] {
                assert_lossless(src);
                let res = lex(src);
                assert!(res.tokens.iter().any(|t| t.kind == TokenKind::StringStart));
                assert!(res.tokens.iter().any(|t| t.kind == TokenKind::InterpStart));
                assert!(res.tokens.iter().any(|t| t.kind == TokenKind::StringEnd));
            }
        }
    }
}
