use serde_json::{Value, json};
use themoretheless_tokenizer_forma::{evaluate::evaluate, parse_expression};

fn run(source: &str, rows: &Value) -> Value {
    evaluate(&parse_expression(source).unwrap(), &mut |name, _| {
        assert_eq!(name, "props.rows");
        Ok(rows.clone())
    })
    .unwrap()
}

#[test]
fn keyed_collections_preserve_first_values_order_and_structural_equality() {
    let rows = json!([
        {"k":-0.0}, {"k":"0"}, {"k":0}, {"k":false}, {}, {"k":null},
        {"k":[1,{"a":1,"b":2}]}, {"k":[1.0,{"b":2,"a":1.0}]},
        {"k":1}, {"k":1.0}, {"k":true}, {"k":{"a":1}}, {"k":{"a":1.0}}
    ]);
    let expected = [
        [0, 2],
        [1, 1],
        [3, 3],
        [4, 5],
        [6, 7],
        [8, 9],
        [10, 10],
        [11, 12],
    ];
    let unique = run("unique(props.rows, 'k')", &rows);
    let groups = run("groupBy(props.rows, 'k')", &rows);
    assert_eq!(unique.as_array().unwrap().len(), expected.len());
    assert_eq!(groups.as_array().unwrap().len(), expected.len());
    for (i, [first, last]) in expected.into_iter().enumerate() {
        assert_eq!(unique[i], rows[first]);
        assert_eq!(groups[i]["key"], rows[first]["k"]);
        let members = &groups[i]["items"];
        assert_eq!(members[0], rows[first]);
        assert_eq!(
            members.as_array().unwrap().len(),
            if first == last { 1 } else { 2 }
        );
        assert_eq!(members.as_array().unwrap().last(), Some(&rows[last]));
    }
    assert!(groups[0]["key"].as_f64().unwrap().is_sign_negative());
}

#[test]
fn unique_keeps_first_representations_across_the_linear_scan_boundary() {
    let mut rows: Vec<_> = (0..64).map(Value::from).collect();
    let mut expected = rows.clone();
    rows.extend([json!(0.0), json!(1.0), json!(-0.0), json!(63.0)]);
    rows.extend([json!(9007199254740992_u64), json!(9007199254740993_u64)]);
    expected.push(json!(9007199254740992_u64));
    assert_eq!(
        run("unique(props.rows)", &Value::Array(rows)),
        Value::Array(expected)
    );
}
