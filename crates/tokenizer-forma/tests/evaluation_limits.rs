use themoretheless_tokenizer_forma::{evaluate::evaluate, parse_expression};

fn eval(source: &str) -> Result<serde_json::Value, themoretheless_tokenizer_forma::Diagnostic> {
    evaluate(
        &parse_expression(source).unwrap(),
        &mut |_, _| unreachable!(),
    )
}

#[test]
fn generated_strings_share_the_byte_limit() {
    for source in [
        "join(split(repeat(',', 128), ','), repeat('a', 65536))",
        "join(split('a,b', ','), repeat('é', 32768))",
        "replace('aa', 'a', repeat('x', 32769))",
        "replace('é', '', repeat('x', 32768))",
        "repeat('x', 65536) + 'x'",
    ] {
        assert_eq!(
            eval(source).err().map(|e| e.code),
            Some("size-limit"),
            "{source}"
        );
    }
    assert_eq!(
        eval("join(split('a,b', ','), repeat('é', 32767))")
            .unwrap()
            .as_str()
            .unwrap()
            .len(),
        65536
    );
    assert_eq!(eval("replace('é', '', 'x')").unwrap(), "xéx");
    assert_eq!(
        eval("join(split('', ','), repeat('é', 32768))").unwrap(),
        ""
    );
}

#[test]
fn split_bounds_items_and_preserves_empty_strings() {
    assert_eq!(
        eval("split(repeat(',', 4095), ',')")
            .unwrap()
            .as_array()
            .unwrap()
            .len(),
        4096
    );
    assert_eq!(
        eval("split(repeat(',', 4096), ',')").err().map(|e| e.code),
        Some("size-limit")
    );
    assert_eq!(
        eval("split('é', '')").unwrap(),
        serde_json::json!(["", "é", ""])
    );
}

#[test]
fn one_evaluation_shares_a_budget_across_siblings() {
    // Each intermediate is legal individually. Only the small lengths survive.
    for source in ["len(repeat('é', 32768))", "len(range(0, 4096))"] {
        let item = parse_expression(source).unwrap();
        let many = serde_json::Value::Array(vec![item.clone(); 129]);
        let result = evaluate(&many, &mut |_, _| unreachable!());
        assert_eq!(result.err().map(|e| e.code), Some("size-limit"), "{source}");
        assert!(evaluate(&item, &mut |_, _| unreachable!()).is_ok());
    }
}

#[test]
fn budget_applies_to_resolver_values_and_skips_untaken_branches() {
    let reference = parse_expression("props.data").unwrap();
    let huge = || serde_json::json!({"nested": ["é".repeat(4 * 1024 * 1024)]});
    let result = evaluate(&reference, &mut |_, _| Ok(huge()));
    assert_eq!(result.err().map(|e| e.code), Some("size-limit"));
    assert_eq!(eval("true ? 1 : props.data").unwrap().as_f64(), Some(1.0));
}
