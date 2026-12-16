//! CLI for the Mica data, config, and client-server wire language.

#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use mica::{
    Diagnostic, EvalOptions, FsLoader, Value, eval_str, eval_stream, eval_with_options, format_str,
    lex, parse, to_json_compact, to_json_pretty, to_mica_compact, to_mica_pretty, to_toml, to_yaml,
    validate_payload,
};

#[derive(Clone, Copy)]
enum OutFormat {
    Mica,
    MicaCompact,
    Json,
    JsonCompact,
    Yaml,
    Toml,
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() || matches!(args[0].as_str(), "-h" | "--help" | "help") {
        print_help();
        return ExitCode::SUCCESS;
    }
    if matches!(args[0].as_str(), "-V" | "--version" | "version") {
        println!("mica {}", env!("CARGO_PKG_VERSION"));
        return ExitCode::SUCCESS;
    }

    match args[0].as_str() {
        "eval" => cmd_eval(&args[1..]),
        "validate" => cmd_validate(&args[1..]),
        "from-json" => cmd_from_json(&args[1..]),
        "check" => cmd_check(&args[1..]),
        "fmt" => cmd_fmt(&args[1..]),
        "lex" => cmd_lex(&args[1..]),
        "ast" => cmd_ast(&args[1..]),
        other => {
            eprintln!("error: unknown subcommand `{other}`");
            print_help();
            ExitCode::from(2)
        }
    }
}

fn print_help() {
    println!(
        "\
mica {} — human-readable data, contract & client-server wire language

USAGE:
  mica eval [file|-] [--format mica|mica-compact|json|json-compact|yaml|toml]
                     [--tabular] [--wire] [--stream] [--var k=v]... [--allow-env]
  mica validate [payload|-] --schema <schema.mica> --type <Name> [--wire]
  mica from-json [file|-] [--compact] [--tabular] [--stats]
  mica check [file|-] [--wire] [--var k=v]... [--allow-env]
  mica fmt [file|-] [--check] [--write]
  mica lex [file|-]
  mica ast [file|-]",
        env!("CARGO_PKG_VERSION")
    );
}

struct EvalFlags {
    target: String,
    format: OutFormat,
    tabular: bool,
    wire: bool,
    stream: bool,
    vars: BTreeMap<String, Value>,
    allow_env: bool,
}

fn parse_eval_flags(args: &[String]) -> Result<EvalFlags, String> {
    let mut target: Option<String> = None;
    let mut format = OutFormat::Json;
    let mut tabular = false;
    let mut wire = false;
    let mut stream = false;
    let mut vars = BTreeMap::new();
    let mut allow_env = false;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--format" | "-f" => {
                i += 1;
                let f = args.get(i).ok_or("missing value after --format")?;
                format = match f.as_str() {
                    "mica" => OutFormat::Mica,
                    "mica-compact" => OutFormat::MicaCompact,
                    "json" => OutFormat::Json,
                    "json-compact" => OutFormat::JsonCompact,
                    "yaml" => OutFormat::Yaml,
                    "toml" => OutFormat::Toml,
                    other => return Err(format!("unknown output format `{other}`")),
                };
            }
            "--tabular" => tabular = true,
            "--wire" => wire = true,
            "--stream" => stream = true,
            "--var" => {
                i += 1;
                let kv = args.get(i).ok_or("missing `k=v` after --var")?;
                let (k, v) = kv
                    .split_once('=')
                    .ok_or_else(|| format!("expected `key=value` for --var, got `{kv}`"))?;
                vars.insert(k.to_owned(), parse_cli_var(v));
            }
            "--allow-env" => allow_env = true,
            flag if flag.starts_with("--") => return Err(format!("unknown flag `{flag}`")),
            arg => {
                if target.is_some() {
                    return Err(format!("unexpected extra argument `{arg}`"));
                }
                target = Some(arg.to_owned());
            }
        }
        i += 1;
    }

    Ok(EvalFlags {
        target: target.unwrap_or_else(|| "-".to_owned()),
        format,
        tabular,
        wire,
        stream,
        vars,
        allow_env,
    })
}

fn parse_cli_var(raw: &str) -> Value {
    if raw == "true" {
        return Value::Bool(true);
    }
    if raw == "false" {
        return Value::Bool(false);
    }
    if raw == "null" {
        return Value::Null;
    }
    if let Ok(n) = raw.parse::<i64>() {
        return Value::Int(n);
    }
    if let Ok(f) = raw.parse::<f64>()
        && f.is_finite()
    {
        return Value::Float(f);
    }
    let lexed = lex(raw);
    if lexed.diagnostics.is_empty()
        && lexed.tokens.len() == 1
        && matches!(
            lexed.tokens[0].kind,
            mica::TokenKind::Duration
                | mica::TokenKind::Size
                | mica::TokenKind::Timestamp
                | mica::TokenKind::Bytes
        )
        && let Ok(val) = eval_str(raw)
    {
        return val;
    }
    Value::String(raw.to_owned())
}

fn read_input(target: &str) -> Result<(String, Option<PathBuf>), String> {
    if target == "-" {
        let mut buf = String::new();
        std::io::stdin()
            .read_to_string(&mut buf)
            .map_err(|e| format!("failed to read stdin: {e}"))?;
        Ok((buf, None))
    } else {
        let path = PathBuf::from(target);
        let content = std::fs::read_to_string(&path)
            .map_err(|e| format!("cannot read `{}`: {e}", path.display()))?;
        Ok((content, Some(path)))
    }
}

fn build_options(flags: &EvalFlags, path: Option<&Path>) -> EvalOptions {
    let mut opts = if flags.wire {
        EvalOptions::wire_safe()
    } else {
        let base_dir = path
            .and_then(|p| p.parent().map(Path::to_path_buf))
            .or_else(|| std::env::current_dir().ok());
        EvalOptions {
            allow_env: flags.allow_env,
            loader: Some(Box::new(FsLoader::new(base_dir))),
            ..EvalOptions::default()
        }
    };
    opts.vars = flags.vars.clone();
    opts.file_name = path.map(|p| {
        std::fs::canonicalize(p)
            .unwrap_or_else(|_| p.to_path_buf())
            .display()
            .to_string()
    });
    opts
}

fn print_diagnostics(diags: &[Diagnostic], source: &str) {
    for d in diags {
        let src_ref = match &d.file {
            None => Some(source),
            Some(_) => None,
        };
        eprintln!("{}", d.render(src_ref));
    }
}

fn emit_value(val: &Value, format: OutFormat, tabular: bool, source: &str) -> Result<(), ExitCode> {
    match format {
        OutFormat::Mica => print!("{}", to_mica_pretty(val)),
        OutFormat::MicaCompact => println!("{}", to_mica_compact(val, tabular)),
        OutFormat::Json => println!("{}", to_json_pretty(val)),
        OutFormat::JsonCompact => println!("{}", to_json_compact(val)),
        OutFormat::Yaml => print!("{}", to_yaml(val)),
        OutFormat::Toml => match to_toml(val) {
            Ok(s) => print!("{s}"),
            Err(d) => {
                eprintln!("{}", d.render(Some(source)));
                return Err(ExitCode::FAILURE);
            }
        },
    }
    Ok(())
}

fn cmd_eval(args: &[String]) -> ExitCode {
    let flags = match parse_eval_flags(args) {
        Ok(f) => f,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::from(2);
        }
    };
    let (source, path) = match read_input(&flags.target) {
        Ok(res) => res,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::FAILURE;
        }
    };
    let opts = build_options(&flags, path.as_deref());

    if flags.stream {
        let frames = match eval_stream(&source, opts) {
            Ok(v) => v,
            Err(diags) => {
                print_diagnostics(&diags, &source);
                return ExitCode::FAILURE;
            }
        };
        for (i, val) in frames.iter().enumerate() {
            if i > 0 && matches!(flags.format, OutFormat::Mica | OutFormat::Yaml) {
                println!("---");
            }
            if let Err(code) = emit_value(val, flags.format, flags.tabular, &source) {
                return code;
            }
        }
        return ExitCode::SUCCESS;
    }

    let val = match eval_with_options(&source, opts) {
        Ok(v) => v,
        Err(diags) => {
            print_diagnostics(&diags, &source);
            return ExitCode::FAILURE;
        }
    };
    match emit_value(&val, flags.format, flags.tabular, &source) {
        Ok(()) => ExitCode::SUCCESS,
        Err(c) => c,
    }
}

fn cmd_validate(args: &[String]) -> ExitCode {
    let mut target: Option<String> = None;
    let mut schema_path: Option<String> = None;
    let mut type_name: Option<String> = None;
    let mut wire = false;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--schema" | "-s" => {
                i += 1;
                schema_path = args.get(i).cloned();
            }
            "--type" | "-t" => {
                i += 1;
                type_name = args.get(i).cloned();
            }
            "--wire" => wire = true,
            flag if flag.starts_with("--") => {
                eprintln!("error: unknown flag `{flag}`");
                return ExitCode::from(2);
            }
            arg => {
                if target.is_some() {
                    eprintln!("error: unexpected argument `{arg}`");
                    return ExitCode::from(2);
                }
                target = Some(arg.to_owned());
            }
        }
        i += 1;
    }

    let Some(schema_file) = schema_path else {
        eprintln!("error: `--schema <file.mica>` is required");
        return ExitCode::from(2);
    };
    let Some(schema_name) = type_name else {
        eprintln!("error: `--type <Name>` is required");
        return ExitCode::from(2);
    };

    let schema_src = match std::fs::read_to_string(&schema_file) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("error: cannot read schema `{schema_file}`: {e}");
            return ExitCode::FAILURE;
        }
    };
    let (payload_src, _) = match read_input(target.as_deref().unwrap_or("-")) {
        Ok(res) => res,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::FAILURE;
        }
    };

    let opts = if wire {
        EvalOptions::wire_safe()
    } else {
        EvalOptions::default()
    };

    match validate_payload(&payload_src, &schema_src, &schema_name, opts) {
        Ok(val) => {
            println!("{}", to_json_pretty(&val));
            ExitCode::SUCCESS
        }
        Err(diags) => {
            print_diagnostics(&diags, &payload_src);
            ExitCode::FAILURE
        }
    }
}

fn cmd_from_json(args: &[String]) -> ExitCode {
    let mut target: Option<String> = None;
    let mut compact = false;
    let mut tabular = false;
    let mut stats = false;

    for arg in args {
        match arg.as_str() {
            "--compact" => compact = true,
            "--tabular" => tabular = true,
            "--stats" => stats = true,
            flag if flag.starts_with("--") => {
                eprintln!("error: unknown flag `{flag}`");
                return ExitCode::from(2);
            }
            other => {
                if target.is_some() {
                    eprintln!("error: unexpected argument `{other}`");
                    return ExitCode::from(2);
                }
                target = Some(other.to_owned());
            }
        }
    }

    let (source, _) = match read_input(target.as_deref().unwrap_or("-")) {
        Ok(res) => res,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::FAILURE;
        }
    };

    let val = match eval_str(&source) {
        Ok(v) => v,
        Err(diags) => {
            print_diagnostics(&diags, &source);
            return ExitCode::FAILURE;
        }
    };

    let rendered = if compact {
        let mut s = to_mica_compact(&val, tabular);
        s.push('\n');
        s
    } else {
        to_mica_pretty(&val)
    };
    print!("{rendered}");

    if stats {
        let json_min = to_json_compact(&val);
        let mica_len = rendered.trim_end().len();
        let json_len = json_min.len();
        let pct = if json_len > 0 {
            100.0 * (1.0 - (mica_len as f64 / json_len as f64))
        } else {
            0.0
        };
        eprintln!("stats: json={json_len}B mica={mica_len}B ({pct:.1}% smaller)");
    }

    ExitCode::SUCCESS
}

fn cmd_check(args: &[String]) -> ExitCode {
    let flags = match parse_eval_flags(args) {
        Ok(f) => f,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::from(2);
        }
    };
    let (source, path) = match read_input(&flags.target) {
        Ok(res) => res,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::FAILURE;
        }
    };
    let opts = build_options(&flags, path.as_deref());
    match eval_with_options(&source, opts) {
        Ok(_) => ExitCode::SUCCESS,
        Err(diags) => {
            print_diagnostics(&diags, &source);
            ExitCode::FAILURE
        }
    }
}

fn cmd_fmt(args: &[String]) -> ExitCode {
    let mut target: Option<String> = None;
    let mut check_only = false;
    let mut write_in_place = false;

    for arg in args {
        match arg.as_str() {
            "--check" => check_only = true,
            "--write" | "-w" => write_in_place = true,
            flag if flag.starts_with("--") => {
                eprintln!("error: unknown flag `{flag}`");
                return ExitCode::from(2);
            }
            other => {
                if target.is_some() {
                    eprintln!("error: unexpected extra argument `{other}`");
                    return ExitCode::from(2);
                }
                target = Some(other.to_owned());
            }
        }
    }

    let target = target.unwrap_or_else(|| "-".to_owned());
    let (source, path) = match read_input(&target) {
        Ok(res) => res,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::FAILURE;
        }
    };

    let formatted = match format_str(&source) {
        Ok(s) => s,
        Err(diags) => {
            print_diagnostics(&diags, &source);
            return ExitCode::FAILURE;
        }
    };

    if check_only {
        if formatted == source {
            return ExitCode::SUCCESS;
        }
        eprintln!("format check failed: `{target}` is not formatted");
        return ExitCode::FAILURE;
    }

    if write_in_place {
        let Some(p) = path else {
            eprintln!("error: cannot use --write with stdin");
            return ExitCode::from(2);
        };
        if let Err(e) = std::fs::write(&p, formatted.as_bytes()) {
            eprintln!("error: cannot write `{}`: {e}", p.display());
            return ExitCode::FAILURE;
        }
        return ExitCode::SUCCESS;
    }

    print!("{formatted}");
    ExitCode::SUCCESS
}

fn cmd_lex(args: &[String]) -> ExitCode {
    let target = args.first().map_or("-", String::as_str);
    let (source, _) = match read_input(target) {
        Ok(res) => res,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::FAILURE;
        }
    };
    let lexed = lex(&source);
    for tok in &lexed.tokens {
        println!(
            "{:?} {}..{} {:?}",
            tok.kind,
            tok.span.start,
            tok.span.end,
            tok.text(&source)
        );
    }
    if !lexed.diagnostics.is_empty() {
        print_diagnostics(&lexed.diagnostics, &source);
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

fn cmd_ast(args: &[String]) -> ExitCode {
    let target = args.first().map_or("-", String::as_str);
    let (source, _) = match read_input(target) {
        Ok(res) => res,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::FAILURE;
        }
    };
    let parsed = parse(&source);
    if let Some(doc) = &parsed.document {
        println!("{doc:#?}");
    }
    if !parsed.diagnostics.is_empty() {
        print_diagnostics(&parsed.diagnostics, &source);
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}
