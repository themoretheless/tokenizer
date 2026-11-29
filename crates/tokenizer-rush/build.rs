//! Index the checked-in Rush standard library without parsing it on every startup.
//! Each function has one executable example immediately before its definition.
use std::{env, fmt::Write, fs, path::PathBuf};

fn main() {
    println!("cargo:rerun-if-changed=stdlib");
    let mut paths: Vec<_> = fs::read_dir("stdlib")
        .unwrap()
        .map(|p| p.unwrap().path())
        .filter(|p| p.extension().is_some_and(|s| s == "r"))
        .collect();
    paths.sort();
    let mut out = String::from("pub(crate) const ROUTINES: &[Routine] = &[\n");
    let mut entries = String::from("pub(crate) const ENTRIES: &[(&str,Builtin)] = &[\n");
    let mut names = std::collections::BTreeSet::new();
    for path in paths {
        let text = fs::read_to_string(&path).unwrap();
        for block in text.split("//> ").skip(1) {
            let (example, source) = block.split_once('\n').unwrap();
            let (call, expected) = example
                .split_once(" ==> ")
                .expect("expected executable example");
            let (sequence, source) = source
                .strip_prefix("// sequence\n")
                .map_or((false, source), |s| (true, s));
            let signature = source
                .trim_start()
                .strip_prefix("fn ")
                .unwrap()
                .split_once(')')
                .unwrap()
                .0;
            let (name, params) = signature.split_once('(').unwrap();
            assert!(names.insert(name.to_owned()), "duplicate routine {name}");
            let arity = params.split(',').count();
            let program = format!("{}\n{name}", source.trim());
            let module = format!("std/collections/{name}");
            let id = names.len() - 1;
            writeln!(out,"Routine {{sequence:{sequence},name:{name:?}, arity:{arity}, source:{program:?}, module:{module:?}, example:({call:?},{expected:?})}},").unwrap();
            writeln!(entries, "({name:?},Builtin::Routine(RoutineId({id}))),").unwrap();
        }
    }
    out.push_str("];\n");
    entries.push_str("];\n");
    fs::write(
        PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("routines.rs"),
        out + &entries,
    )
    .unwrap();
}
