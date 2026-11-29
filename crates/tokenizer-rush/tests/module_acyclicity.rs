//! Architectural guard: the runtime substrate (tree-walk engine, shared value
//! layer) must not depend on the bytecode engine. The bytecode engine builds
//! on the runtime, never the reverse; `runtime` sees engine-produced values
//! only through the `NativeClosure` / `NativeSequence` / `NativeIterator`
//! traits in `runtime/native.rs`.
//!
//! Runs in CI via the workspace `cargo test` invocation.
use std::path::{Path, PathBuf};

fn rush_src(subpath: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("src")
        .join(subpath)
}

fn collect_rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let mut entries: Vec<_> = std::fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("cannot read {}: {e}", dir.display()))
        .map(|entry| entry.unwrap().path())
        .collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            collect_rs_files(&path, out);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            out.push(path);
        }
    }
}

/// Substrate files that must stay engine-agnostic.
fn substrate_files() -> Vec<PathBuf> {
    let mut files = vec![
        rush_src("runtime.rs"),
        rush_src("ops.rs"),
        rush_src("memory.rs"),
    ];
    collect_rs_files(&rush_src("runtime"), &mut files);
    files
}

#[test]
fn runtime_substrate_does_not_reference_bytecode() {
    const FORBIDDEN: &[&str] = &["crate::bytecode", "crate::Bytecode"];
    let mut offenders = Vec::new();
    for file in substrate_files() {
        let text = std::fs::read_to_string(&file)
            .unwrap_or_else(|e| panic!("cannot read {}: {e}", file.display()));
        for (line_no, line) in text.lines().enumerate() {
            for needle in FORBIDDEN {
                if line.contains(needle) {
                    offenders.push(format!(
                        "{}:{}: {needle}: {}",
                        file.display(),
                        line_no + 1,
                        line.trim()
                    ));
                }
            }
        }
    }
    assert!(
        offenders.is_empty(),
        "runtime substrate must not reference the bytecode engine:\n{}",
        offenders.join("\n")
    );
}
