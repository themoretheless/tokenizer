use std::collections::BTreeMap;
use std::process::Command;

use mica::{
    EvalOptions, MemoryLoader, Value, check_str, eval_str, eval_stream, eval_with_options,
    format_str, to_json_compact, to_json_pretty, to_mica_compact, to_mica_pretty, to_toml, to_yaml,
    validate_payload,
};

#[test]
fn strict_json_is_valid_mica() {
    let json = r#"{
        "city": "Москва",
        "emoji": "\uD83D\uDE00",
        "count": 42,
        "ratio": -1.25e+2,
        "enabled": true,
        "nothing": null,
        "tags": ["a", "b\/c"],
        "empty_braces": "{}",
        "json_inside_str": "{\"k\": 1}",
        "from": "compat-keyword-key"
    }"#;
    let val = eval_str(json).expect("valid JSON must evaluate");
    assert_eq!(val.get("city").and_then(Value::as_str), Some("Москва"));
    assert_eq!(val.get("emoji").and_then(Value::as_str), Some("😀"));
    assert_eq!(val.get("count").and_then(Value::as_i64), Some(42));
    assert_eq!(val.get("ratio").and_then(Value::as_f64), Some(-125.0));
    assert_eq!(val.get("enabled").and_then(Value::as_bool), Some(true));
    assert!(val.get("nothing").is_some_and(Value::is_null));
    assert_eq!(val.get("empty_braces").and_then(Value::as_str), Some("{}"));
    assert_eq!(
        val.get("json_inside_str").and_then(Value::as_str),
        Some("{\"k\": 1}")
    );
    assert_eq!(
        val.get("from").and_then(Value::as_str),
        Some("compat-keyword-key")
    );
    let tags = val.get("tags").and_then(Value::as_list).unwrap();
    assert_eq!(tags[1].as_str(), Some("b/c"));
}

#[test]
fn human_readable_indentation_bare_strings_norway_and_urls() {
    let src = r#"
    # YAML-style comment
    // C-style comment
    name: billing-api
    country: NO
    flag: yes
    mode: on
    url: https://api.example.com/v1/docs#auth
    version: 1.2.3
    host: 0.0.0.0
    color: #ff00aa
    greeting: hello {name} from {country}!

    server:
      port: 8080
      workers: 4
      max_conns = workers * 100
      tags:
        - core
        - api

    users:
      - id: 1
        name: Alice
      - id: 2
        name: Bob
    "#;
    let val = eval_str(src).expect("human-readable Mica config");
    assert_eq!(val.get("name").and_then(Value::as_str), Some("billing-api"));
    // No YAML Norway traps!
    assert_eq!(val.get("country").and_then(Value::as_str), Some("NO"));
    assert_eq!(val.get("flag").and_then(Value::as_str), Some("yes"));
    assert_eq!(val.get("mode").and_then(Value::as_str), Some("on"));
    assert_eq!(
        val.get("url").and_then(Value::as_str),
        Some("https://api.example.com/v1/docs#auth")
    );
    assert_eq!(val.get("version").and_then(Value::as_str), Some("1.2.3"));
    assert_eq!(val.get("host").and_then(Value::as_str), Some("0.0.0.0"));
    assert_eq!(val.get("color").and_then(Value::as_str), Some("#ff00aa"));
    assert_eq!(
        val.get("greeting").and_then(Value::as_str),
        Some("hello billing-api from NO!")
    );

    let server = val.get("server").unwrap();
    assert_eq!(server.get("port").and_then(Value::as_i64), Some(8080));
    assert_eq!(server.get("max_conns").and_then(Value::as_i64), Some(400));
    let tags = server.get("tags").and_then(Value::as_list).unwrap();
    assert_eq!(
        tags,
        &[
            Value::String("core".to_owned()),
            Value::String("api".to_owned())
        ]
    );

    let users = val.get("users").and_then(Value::as_list).unwrap();
    assert_eq!(users.len(), 2);
    assert_eq!(users[0].get("name").and_then(Value::as_str), Some("Alice"));
    assert_eq!(users[1].get("id").and_then(Value::as_i64), Some(2));
}

#[test]
fn timestamps_bytes_and_rich_wire_types() {
    let src = r#"
    created_at: 2026-12-15T18:30:00Z
    birth_date: 1995-05-01
    token: b64"SGVsbG8="
    magic: hex"de ad be ef"
    combined = token + hex"21"
    token_len = token.len
    token_b64 = token.base64
    "#;
    let val = eval_str(src).expect("timestamp and bytes");
    assert_eq!(
        val.get("created_at").and_then(Value::as_timestamp),
        Some("2026-12-15T18:30:00Z")
    );
    assert_eq!(
        val.get("birth_date").and_then(Value::as_timestamp),
        Some("1995-05-01")
    );
    assert_eq!(
        val.get("token").and_then(Value::as_bytes),
        Some(b"Hello".as_slice())
    );
    assert_eq!(
        val.get("magic").and_then(Value::as_bytes),
        Some(&[0xDE, 0xAD, 0xBE, 0xEF][..])
    );
    assert_eq!(
        val.get("combined").and_then(Value::as_bytes),
        Some(b"Hello!".as_slice())
    );
    assert_eq!(val.get("token_len").and_then(Value::as_i64), Some(5));
    assert_eq!(
        val.get("token_b64").and_then(Value::as_str),
        Some("SGVsbG8=")
    );
}

#[test]
fn human_schemas_indented_when_and_constraints() {
    let src = r#"
    schema Service:
      name:     text, len >= 2, match /^[a-z0-9-]+$/
      env:      dev | staging | prod = dev
      port:     int 1..65535 = 8080
      replicas: int > 0 = 1
      timeout:  duration 100ms..30s = 2s
      memory:   size <= 4GiB = 512MiB
      tags:     [text], unique = []
      labels:   {text: int} = {}
      url:      https://{name}.{env}.internal:{port}

      when env == "prod":
        check replicas >= 2 : "prod requires at least 2 replicas"

    as Service

    name: billing-api
    env: prod
    replicas: 3
    tags:
      - core
      - api
    labels:
      tier: 1
    "#;
    let val = eval_str(src).expect("human schema passes");
    assert_eq!(
        val.get("url").and_then(Value::as_str),
        Some("https://billing-api.prod.internal:8080")
    );
    assert_eq!(
        val.get("timeout").and_then(Value::as_duration_nanos),
        Some(2_000_000_000)
    );
    assert_eq!(
        val.get("memory").and_then(Value::as_size_bytes),
        Some(512 * 1024 * 1024)
    );

    // `when env == "prod"` fails when replicas == 1
    let bad_prod = r#"
    schema Service:
      env: dev | prod
      replicas: int > 0
      when env == "prod":
        check replicas >= 2 : "prod requires at least 2 replicas"
    as Service
    env: prod
    replicas: 1
    "#;
    let err = eval_str(bad_prod).unwrap_err();
    assert_eq!(err[0].code, "check-failed");
    assert!(err[0].message.contains("prod requires at least 2 replicas"));

    // Closed schema rejects unknown field with typo hint
    let typo = r#"
    schema Item:
      price: int > 0
    as Item
    prcie: 100
    "#;
    let err = eval_str(typo).unwrap_err();
    assert_eq!(err[0].code, "unknown-field");
    assert!(err[0].notes.iter().any(|n| n.contains("price")));
}

#[test]
fn tabular_typed_arrays_and_wire_compression() {
    let src = r#"
    @type User(id: int > 0, name: text, role: admin | user = user)

    users: @User[
      1, Alice, admin
      2, Bob
      3, Carol, user
    ]
    "#;
    let val = eval_str(src).expect("tabular array evaluates");
    let users = val.get("users").and_then(Value::as_list).unwrap();
    assert_eq!(users.len(), 3);
    assert_eq!(users[0].get("role").and_then(Value::as_str), Some("admin"));
    assert_eq!(users[1].get("role").and_then(Value::as_str), Some("user"));
    assert_eq!(users[2].get("name").and_then(Value::as_str), Some("Carol"));

    // Cell constraint violation
    let bad_cell = r#"
    @type User(id: int > 0, name: text)
    users: @User[
      0, Alice
    ]
    "#;
    assert_eq!(
        eval_str(bad_cell).unwrap_err()[0].code,
        "constraint-violation"
    );

    // Too many columns
    let too_wide = r#"
    @type User(id: int, name: text)
    users: @User[
      1, Alice, extra
    ]
    "#;
    assert_eq!(
        eval_str(too_wide).unwrap_err()[0].code,
        "constraint-violation"
    );

    // Automatic tabular compression vs compact JSON on realistic API list
    let json_payload = r#"{
      "items": [
        {"id": 1, "sku": "KB-01", "name": "Mechanical Keyboard", "price_cents": 12900, "in_stock": true},
        {"id": 2, "sku": "MS-02", "name": "Wireless Mouse", "price_cents": 5900, "in_stock": true},
        {"id": 3, "sku": "HD-03", "name": "USB-C Hub", "price_cents": 4500, "in_stock": false},
        {"id": 4, "sku": "MN-04", "name": "4K Monitor", "price_cents": 49900, "in_stock": true}
      ]
    }"#;
    let parsed = eval_str(json_payload).unwrap();
    let json_compact = to_json_compact(&parsed);
    let mica_compact = to_mica_compact(&parsed, true);
    let mica_pretty = to_mica_pretty(&parsed);

    assert!(
        mica_compact.len() < json_compact.len(),
        "expected tabular compact Mica ({}) to be smaller than JSON ({})",
        mica_compact.len(),
        json_compact.len()
    );
    // Lossless round-trip!
    assert_eq!(eval_str(&mica_compact).unwrap(), parsed);
    assert_eq!(eval_str(&mica_pretty).unwrap(), parsed);
}

#[test]
fn wire_anchors_patching_and_anti_bomb_budget() {
    let src = r#"
    &default_meta: { region: eu-west, cache: 5s }

    service_a: *default_meta + { name: auth, cache: 15s }
    service_b: *default_meta + { name: users }
    "#;
    let val = eval_str(src).expect("anchors and patching");
    let a = val.get("service_a").unwrap();
    let b = val.get("service_b").unwrap();
    assert_eq!(a.get("region").and_then(Value::as_str), Some("eu-west"));
    assert_eq!(
        a.get("cache").and_then(Value::as_duration_nanos),
        Some(15_000_000_000)
    );
    assert_eq!(
        b.get("cache").and_then(Value::as_duration_nanos),
        Some(5_000_000_000)
    );

    // Anchor bomb ("billion laughs") defeated by EvalOptions::wire_safe()
    let bomb = r#"
    &a0: [1, 1, 1, 1, 1, 1, 1, 1, 1, 1]
    &a1: [*a0, *a0, *a0, *a0, *a0, *a0, *a0, *a0, *a0, *a0]
    &a2: [*a1, *a1, *a1, *a1, *a1, *a1, *a1, *a1, *a1, *a1]
    &a3: [*a2, *a2, *a2, *a2, *a2, *a2, *a2, *a2, *a2, *a2]
    &a4: [*a3, *a3, *a3, *a3, *a3, *a3, *a3, *a3, *a3, *a3]
    payload: *a4
    "#;
    let err = eval_with_options(bomb, EvalOptions::wire_safe()).unwrap_err();
    assert_eq!(err[0].code, "budget-exceeded");
}

#[test]
fn streaming_frames_and_server_contract_validation() {
    let stream = r#"
    @type Event(id: int > 0, kind: click | purchase, ts: timestamp)
    frame: 0
    events: @Event[
      1, click, 2026-12-15T10:00:00Z
    ]
    ---
    frame: 1
    events: @Event[
      2, purchase, 2026-12-15T10:05:00Z
    ]
    "#;
    let frames = eval_stream(stream, EvalOptions::wire_safe()).expect("stream evaluates");
    assert_eq!(frames.len(), 2);
    assert_eq!(frames[0].get("frame").and_then(Value::as_i64), Some(0));
    assert_eq!(frames[1].get("frame").and_then(Value::as_i64), Some(1));
    let ev1 = frames[1].get("events").and_then(Value::as_list).unwrap();
    assert_eq!(ev1[0].get("kind").and_then(Value::as_str), Some("purchase"));

    // Server-side `validate_payload`
    let contract = r#"
    schema CreateOrder:
      order_id: text, len >= 3
      amount:   int > 0
      currency: USD | EUR | RUB = USD
    "#;
    let ok_payload = r#"
    order_id: ord-9001
    amount: 2500
    "#;
    let validated = validate_payload(
        ok_payload,
        contract,
        "CreateOrder",
        EvalOptions::wire_safe(),
    )
    .expect("valid payload");
    assert_eq!(
        validated.get("currency").and_then(Value::as_str),
        Some("USD")
    );

    let bad_payload = r#"
    order_id: ord-9001
    amoutn: 2500
    "#;
    let err = validate_payload(
        bad_payload,
        contract,
        "CreateOrder",
        EvalOptions::wire_safe(),
    )
    .unwrap_err();
    assert_eq!(err[0].code, "unknown-field");
    assert!(err[0].notes.iter().any(|n| n.contains("amount")));
}

#[test]
fn extends_self_super_append_and_multi_file_imports() {
    let mut files = BTreeMap::new();
    files.insert(
        "base.mica".to_owned(),
        r#"
        env: dev
        port: 8080
        tags:
          - core
        endpoint: "http://{env}.svc:{port}"
        "#
        .to_owned(),
    );
    files.insert(
        "helpers.mica".to_owned(),
        r#"
        fn make_port(offset) => 8000 + offset
        default_port = make_port(443)
        "#
        .to_owned(),
    );
    let prod = r#"
    extends base.mica
    import helpers.mica as h
    import { default_port } from helpers.mica

    env: prod
    port = default_port
    tags += [prod, v2]
    extra = h.default_port + 1
    "#;
    let opts = EvalOptions {
        loader: Some(Box::new(MemoryLoader::new(files))),
        ..EvalOptions::default()
    };
    let out = eval_with_options(prod, opts).expect("extends + append + import");
    assert_eq!(
        out.get("endpoint").and_then(Value::as_str),
        Some("http://prod.svc:8443")
    );
    assert_eq!(out.get("extra").and_then(Value::as_i64), Some(8444));
    assert_eq!(
        out.get("tags").and_then(Value::as_list).unwrap(),
        &[
            Value::String("core".to_owned()),
            Value::String("prod".to_owned()),
            Value::String("v2".to_owned()),
        ]
    );
}

#[test]
fn constraints_types_ranges_and_where() {
    let ok = r#"
    port: Int(1..=65535) = 8080
    workers: Int(> 0) = 4
    even: Int where _ % 2 == 0 = 12
    slug: String(len >= 3, matches "^[a-z0-9-]+$") = "api-v2"
    tags: List<String>(len >= 1, unique) = ["prod", "edge"]
    labels: Map<String, Int> = { a: 1, b: 2 }
    env: "dev" | "staging" | "prod" = "prod"
    nick: String? = null
    timeout: Duration(100ms..=30s) = 2.5s
    mem: Size(<= 1GiB) = 512MiB
    "#;
    assert!(check_str(ok).is_ok());
    assert!(check_str("port: Int(1..=65535) = 99999").is_err());
    assert!(check_str("even: Int where _ % 2 == 0 = 7").is_err());
    assert!(check_str("timeout: Duration(100ms..=30s) = 50ms").is_err());
    assert!(check_str("mem: Size(<= 1GiB) = 2GiB").is_err());
}

#[test]
fn functions_lambdas_pipes_comprehensions_and_words() {
    let src = r#"
    let prod = true
    fn double(x: int): int => x * 2
    let nums = [1, 2, 3, 4]
    let evens = nums where _ % 2 == 0

    ok = true and not false or false
    mode = if prod then "production" else "development"
    title = "  Hello Mica  " |> trim |> lower |> replace(" ", "-")
    doubled = [for x in evens => double(x), if prod { 100 }]
    endpoints:
      for i, r in ["eu-west", "us-east"]:
        {r}:
          host: "{r}.edge.example.com"
          port = 8000 + i
    "#;
    let val = eval_str(src).expect("functional features");
    assert_eq!(val.get("ok").and_then(Value::as_bool), Some(true));
    assert_eq!(val.get("mode").and_then(Value::as_str), Some("production"));
    assert_eq!(val.get("title").and_then(Value::as_str), Some("hello-mica"));
    assert_eq!(
        val.get("doubled").and_then(Value::as_list).unwrap(),
        &[Value::Int(4), Value::Int(8), Value::Int(100)]
    );
    let ep = val.get("endpoints").unwrap();
    assert_eq!(
        ep.get("us-east")
            .unwrap()
            .get("port")
            .and_then(Value::as_i64),
        Some(8001)
    );
}

#[test]
fn safety_cycles_budgets_hermetic_env_and_vars() {
    // Cycle detection (using `=` expression fields)
    let cycle = "a = b\nb = a";
    let err = eval_str(cycle).unwrap_err();
    assert_eq!(err[0].code, "cyclic-reference");
    assert!(err[0].message.contains("->"));

    // Budget exhaustion
    let infinite = "fn loop(n) => loop(n + 1)\nx = loop(0)";
    let err = eval_with_options(
        infinite,
        EvalOptions {
            max_steps: 500,
            max_depth: 200,
            ..EvalOptions::default()
        },
    )
    .unwrap_err();
    assert_eq!(err[0].code, "budget-exceeded");

    // Hermetic env disabled by default
    assert!(eval_str(r#"x = env("PATH")"#).is_err());

    // Variable injection via EvalOptions
    let mut vars = BTreeMap::new();
    vars.insert("env".to_owned(), Value::String("staging".to_owned()));
    let val = eval_with_options(
        r#"target = var("env", "dev")"#,
        EvalOptions {
            vars,
            ..EvalOptions::default()
        },
    )
    .unwrap();
    assert_eq!(val.get("target").and_then(Value::as_str), Some("staging"));
}

#[test]
fn durations_sizes_and_emitters_work_correctly() {
    let val = eval_str(
        r#"
        country: NO
        flag: yes
        timeout = 1s + 500ms
        mem = 2 * 256MiB
        server:
          port: 8080
          hosts: [a, b]
        "#,
    )
    .unwrap();

    let compact = to_json_compact(&val);
    assert!(compact.contains("\"timeout\":\"1500ms\""));
    let pretty = to_json_pretty(&val);
    assert!(pretty.contains("  \"country\": \"NO\""));

    let yaml = to_yaml(&val);
    assert!(
        yaml.contains("flag: \"yes\""),
        "YAML must quote `yes`: {yaml}"
    );

    let toml = to_toml(&val).expect("valid TOML");
    assert!(toml.contains("country = \"NO\""));
    assert!(toml.contains("[server]\nport = 8080"));
}

#[test]
fn formatter_is_idempotent_and_preserves_semantics() {
    let messy = r#"
    schema S{port:int 1..65535=8080,name:text}
    as S
    name: web
    port: 9000
    "#;
    let formatted1 = format_str(messy).expect("formats cleanly");
    let formatted2 = format_str(&formatted1).expect("re-formats cleanly");
    assert_eq!(formatted1, formatted2, "formatter must be idempotent");
    assert_eq!(eval_str(messy).unwrap(), eval_str(&formatted1).unwrap());
}

#[test]
fn cli_eval_from_json_validate_smoke() {
    let bin = env!("CARGO_BIN_EXE_mica");

    // `mica eval - --format mica-compact --tabular`
    let mut child = Command::new(bin)
        .args(["eval", "-", "--format", "mica-compact", "--tabular"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .expect("spawn mica");
    {
        use std::io::Write as _;
        child
            .stdin
            .as_mut()
            .unwrap()
            .write_all(
                br#"
@type Row(id: int, name: text)
rows: @Row[
  1, Alpha
  2, Beta
]
"#,
            )
            .unwrap();
    }
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "CLI eval failed: {:?}", output);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("@T0[1,Alpha;2,Beta]"), "got: {stdout}");

    // `mica from-json - --compact --tabular`
    let mut fj = Command::new(bin)
        .args(["from-json", "-", "--compact", "--tabular"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .expect("spawn mica from-json");
    {
        use std::io::Write as _;
        fj.stdin
            .as_mut()
            .unwrap()
            .write_all(br#"{"users":[{"id":1,"name":"Alice"},{"id":2,"name":"Bob"}]}"#)
            .unwrap();
    }
    let fj_out = fj.wait_with_output().unwrap();
    assert!(fj_out.status.success());
    let fj_str = String::from_utf8_lossy(&fj_out.stdout);
    assert!(fj_str.contains("@T0[1,Alice;2,Bob]"), "got: {fj_str}");
}
