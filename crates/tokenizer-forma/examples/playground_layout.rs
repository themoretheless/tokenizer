//! Compile the Studio component into static layouts for the browser host.
use serde_json::{Value, json};
use std::io::{self, Read};
use themoretheless_tokenizer_forma::{parse, semantics::evaluate_value};

fn layout(nodes: &Value, props: &Value) -> Vec<Value> {
    let mut result = Vec::new();
    for node in nodes.as_array().unwrap() {
        if node["type"] == "If" {
            let condition = evaluate_value(
                &node["condition"],
                props,
                &json!({}),
                &[],
                false,
                &json!({}),
            )
            .unwrap();
            let branch = if condition.as_bool().unwrap() {
                "children"
            } else {
                "elseChildren"
            };
            result.extend(layout(&node[branch], props));
            continue;
        }
        result.push(json!({
            "type": node["type"], "props": node["props"],
            "action": node["events"]["clicked"], "args": node["eventArgs"]["clicked"],
            "children": layout(&node["children"], props),
        }));
    }
    result
}

fn main() {
    let mut source = String::new();
    io::stdin().read_to_string(&mut source).unwrap();
    let component = parse(&source).unwrap();
    let mut views = json!({});
    for view in ["single", "compare", "matrix"] {
        views[view] = json!(layout(&component["nodes"], &json!({"view":view})));
    }
    println!("{views}");
}
