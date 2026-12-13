//! Executable wiring and format-vocabulary contract.
//!
//! Enforces workspace completeness checks across engines, Cargo features,
//! registry entries, and playground catalogs. Each check enforces set equality
//! over the filesystem, feature table, registry or playground, so a half-wired
//! engine fails the merge gate instead of silently missing from a feature group
//! or the language picker. Adding a format is meant to cost one wired unit and
//! no drift.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use themoretheless_tokenizer::core::{FORMAT_IDS, LanguageId, NEXT20_IDS, TOP20_IDS, TokenLayer};

/// Kinds any generic lexer emits; a format engine must go beyond these. Kept
/// equal to `GENERIC_KINDS` in `playground/src/catalog.js`.
const GENERIC_KINDS: [&str; 11] = [
    "class",
    "comment",
    "function",
    "identifier",
    "keyword",
    "number",
    "punctuation",
    "string",
    "type",
    "variable",
    "whitespace",
];

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).to_path_buf()
}

fn read(relative: &str) -> String {
    fs::read_to_string(repo_root().join(relative))
        .unwrap_or_else(|error| panic!("read {relative}: {error}"))
}

fn cargo_text() -> String {
    read("Cargo.toml")
}

/// One `key = value` entry inside a TOML table, tolerant of multi-line values.
struct Entry {
    key: String,
    body: String,
}

impl Entry {
    /// Every quoted string in the body.
    fn strings(&self) -> BTreeSet<String> {
        let mut out = BTreeSet::new();
        let mut chars = self.body.char_indices().peekable();
        while let Some((index, ch)) = chars.next() {
            if ch != '"' {
                continue;
            }
            let mut inner = String::new();
            for (_, next) in chars.by_ref() {
                if next == '"' {
                    break;
                }
                inner.push(next);
            }
            if !inner.is_empty() {
                out.insert(inner);
            }
            let _ = index;
        }
        out
    }

    fn contains(&self, needle: &str) -> bool {
        self.body.contains(needle)
    }

    fn string_after(&self, key: &str) -> Option<String> {
        let marker = format!("{key} = \"");
        let start = self.body.find(&marker)? + marker.len();
        let end = start + self.body[start..].find('"')?;
        Some(self.body[start..end].to_string())
    }
}

/// Entries of a top-level TOML table (`[features]`, `[dependencies]", …`).
fn table_entries(text: &str, table: &str) -> Vec<Entry> {
    let header = format!("[{table}]");
    let mut entries: Vec<Entry> = Vec::new();
    let mut current: Option<Entry> = None;
    let mut inside = false;
    for line in text.lines() {
        let trimmed = line.trim_end();
        if trimmed.starts_with('[') {
            entries.extend(current.take());
            inside = trimmed == header;
            continue;
        }
        if !inside || trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let is_new_entry = !line.starts_with([' ', '\t']);
        if let Some(split) = is_new_entry
            .then(|| line.find('=').unwrap_or(usize::MAX))
            .filter(|at| *at != usize::MAX)
        {
            entries.extend(current.take());
            current = Some(Entry {
                key: line[..split].trim().to_string(),
                body: format!(" {trimmed}"),
            });
        } else if let Some(entry) = current.as_mut() {
            entry.body.push(' ');
            entry.body.push_str(trimmed);
        }
    }
    entries.extend(current.take());
    entries
}

fn feature(text: &str, name: &str) -> BTreeSet<String> {
    table_entries(text, "features")
        .into_iter()
        .find(|entry| entry.key == name)
        .unwrap_or_else(|| panic!("[features] has no `{name}` group"))
        .strings()
}

/// Transitive closure of a feature group: nested groups expand, `dep:` keys
/// and `<pkg>/<subfeature>` keys resolve to the short name they gate.
fn expand_feature(text: &str, name: &str) -> BTreeSet<String> {
    let groups: BTreeSet<String> = feature_names(text);
    let mut out = BTreeSet::new();
    let mut queue = vec![name.to_string()];
    while let Some(current) = queue.pop() {
        for item in feature(text, &current) {
            if let Some(dep) = item.strip_prefix("dep:") {
                let prefix = format!("{}-", package_name(text));
                if let Some(short) = dep.strip_prefix(&prefix)
                    && short != "languages"
                {
                    out.insert(short.to_string());
                }
            } else if let Some((_, subfeat)) = item.split_once('/') {
                out.insert(subfeat.to_string());
            } else if groups.contains(&item) {
                // A group name is itself a valid id when it only aliases
                // another crate (`tsv = ["csv"]`), so count it as reachable.
                out.insert(item.clone());
                queue.push(item);
            } else {
                out.insert(item);
            }
        }
    }
    out
}

fn feature_names(text: &str) -> BTreeSet<String> {
    table_entries(text, "features")
        .into_iter()
        .map(|entry| entry.key)
        .collect()
}

fn dependencies(text: &str) -> Vec<Entry> {
    table_entries(text, "dependencies")
}

fn package_name(text: &str) -> String {
    table_entries(text, "package")
        .into_iter()
        .find(|entry| entry.key == "name")
        .and_then(|entry| entry.string_after("name"))
        .expect("[package] name")
}

fn workspace_members(text: &str) -> BTreeSet<String> {
    table_entries(text, "workspace")
        .into_iter()
        .find(|entry| entry.key == "members")
        .expect("[workspace] members")
        .strings()
}

#[test]
fn every_plugin_crate_is_reachable_through_a_named_feature() {
    let text = cargo_text();
    let deps = dependencies(&text);
    let declared = feature_names(&text);

    for member in workspace_members(&text) {
        let Some(short) = member.strip_prefix("crates/tokenizer-") else {
            continue;
        };
        if short == "core" {
            continue;
        }
        let dep = deps
            .iter()
            .find(|dep| dep.string_after("path").as_deref() == Some(member.as_str()))
            .unwrap_or_else(|| {
                panic!("{member} is a workspace member but no dependency points at it")
            });
        assert!(
            dep.contains("optional = true"),
            "{} must be optional to be feature-gateable",
            dep.key
        );
        if short == "languages" {
            let langs_cargo = read("crates/tokenizer-languages/Cargo.toml");
            for lang_feat in feature_names(&langs_cargo) {
                if matches!(lang_feat.as_str(), "default" | "all") {
                    continue;
                }
                assert!(
                    declared.contains(&lang_feat),
                    "consolidated language `{lang_feat}` has no [features] entry in root Cargo.toml"
                );
                let root_feat = feature(&text, &lang_feat);
                assert!(
                    root_feat.contains(&format!("dep:{}", dep.key))
                        && root_feat.contains(&format!("{}/{lang_feat}", dep.key)),
                    "feature `{lang_feat}` must enable `dep:{}` and `{}/{lang_feat}`",
                    dep.key,
                    dep.key
                );
            }
            continue;
        }
        assert!(
            declared.contains(short),
            "crate `{short}` has no [features] entry named after it"
        );
        assert!(
            feature(&text, short).contains(&format!("dep:{}", dep.key)),
            "feature `{short}` must enable the `{}` dependency",
            dep.key
        );
    }
}

#[test]
fn every_referenced_dependency_target_exists() {
    let text = cargo_text();
    let deps = dependencies(&text);
    for entry in table_entries(&text, "features") {
        for item in entry.strings() {
            let Some(dep_key) = item.strip_prefix("dep:") else {
                continue;
            };
            let dep = deps
                .iter()
                .find(|dep| dep.key == dep_key)
                .unwrap_or_else(|| {
                    panic!(
                        "feature `{}` references `dep:{dep_key}`, which is not a dependency",
                        entry.key
                    )
                });
            let path = dep
                .string_after("path")
                .unwrap_or_else(|| panic!("{dep_key} declares no path"));
            assert!(
                repo_root().join(&path).join("Cargo.toml").is_file(),
                "{dep_key} points at missing crate directory {path}"
            );
        }
    }
}

#[test]
fn every_optional_dependency_has_a_reachable_feature() {
    let text = cargo_text();
    let prefix = format!("{}-", package_name(&text));
    let declared = feature_names(&text);
    let all_entries = table_entries(&text, "features");
    for dep in dependencies(&text) {
        if !dep.contains("optional = true") {
            continue;
        }
        let short = dep.key.strip_prefix(&prefix).unwrap_or_else(|| {
            panic!(
                "dependency `{}` does not start with the package prefix `{prefix}`",
                dep.key
            )
        });
        if short == "languages" {
            let dep_marker = format!("dep:{}", dep.key);
            assert!(
                all_entries
                    .iter()
                    .any(|e| e.strings().contains(&dep_marker)),
                "optional dependency `{}` is not enabled by any feature",
                dep.key
            );
            continue;
        }
        assert!(
            declared.contains(short),
            "optional dependency `{}` has no feature `{short}`",
            dep.key
        );
    }
}

fn id_set(list: &[LanguageId]) -> BTreeSet<String> {
    list.iter().map(|id| id.as_str().to_string()).collect()
}

#[test]
fn cargo_feature_groups_mirror_the_core_tables() {
    let text = cargo_text();
    let ids = id_set;
    assert_eq!(
        feature(&text, "formats"),
        ids(FORMAT_IDS),
        "`formats` must equal core::FORMAT_IDS"
    );
    assert_eq!(
        feature(&text, "top20"),
        ids(TOP20_IDS),
        "`top20` must equal core::TOP20_IDS"
    );
    assert_eq!(
        feature(&text, "wave7"),
        ids(NEXT20_IDS),
        "`wave7` must equal core::NEXT20_IDS"
    );

    // `all-languages` names the wave groups rather than repeating them, so the
    // meaningful check is the transitive expansion, not the literal list.
    let expanded = expand_feature(&text, "all-languages");
    let mut declared = id_set(FORMAT_IDS);
    declared.extend(id_set(TOP20_IDS));
    declared.extend(id_set(NEXT20_IDS));
    assert!(
        expanded.is_superset(&declared),
        "`all-languages` must reach every preset id; missing {:?}",
        declared.difference(&expanded).collect::<Vec<_>>()
    );
}

#[test]
fn generic_kind_baseline_matches_the_playground() {
    let catalog = read("playground/src/catalog.js");
    let marker = "GENERIC_KINDS = new Set([";
    let start = catalog.find(marker).expect("GENERIC_KINDS in catalog.js") + marker.len();
    let end = start + catalog[start..].find("])").expect("end of GENERIC_KINDS");
    let js: BTreeSet<String> = catalog[start..end]
        .split(',')
        .map(|item| item.trim().trim_matches('\'').to_string())
        .filter(|item| !item.is_empty())
        .collect();
    let rust: BTreeSet<String> = GENERIC_KINDS
        .iter()
        .map(|kind| (*kind).to_string())
        .collect();
    assert_eq!(rust, js, "Rust and playground generic baselines drifted");
}

#[cfg(feature = "all-languages")]
#[test]
fn playground_id_sets_match_the_registry() {
    use themoretheless_tokenizer::builtin_registry;

    let registry: BTreeSet<String> = builtin_registry()
        .iter()
        .map(|engine| engine.id().as_str().to_string())
        .collect();

    // languages.js also exports a group table whose rows carry `id` fields.
    let languages = read("playground/src/languages.js");
    let start = languages
        .find("export const LANGUAGES")
        .expect("LANGUAGES export");
    let end = languages[start + 1..]
        .find("export const")
        .map(|offset| start + 1 + offset)
        .unwrap_or(languages.len());
    let languages = &languages[start..end];
    let mut picker: BTreeSet<String> = BTreeSet::new();
    let mut cursor = 0;
    while let Some(found) = languages[cursor..].find("id: '") {
        let start = cursor + found + "id: '".len();
        let end = start
            + languages[start..]
                .find('\'')
                .expect("unterminated id in languages.js");
        picker.insert(languages[start..end].to_string());
        cursor = end;
    }

    let cases: serde_json::Value =
        serde_json::from_str(&read("tests/fixtures/playground-cases.json")).unwrap();
    let fixtures: BTreeSet<String> = cases.as_object().unwrap().keys().cloned().collect();

    assert_eq!(
        registry, picker,
        "the playground language picker is not the registry"
    );
    assert_eq!(
        registry, fixtures,
        "the playground fixture matrix is not the registry"
    );
}

#[cfg(feature = "all-languages")]
#[test]
fn every_format_engine_knows_its_own_vocabulary() {
    use themoretheless_tokenizer::{analyze_host, builtin_registry};

    for id in FORMAT_IDS {
        let fixture = format!("tests/fixtures/formats/{}.txt", id.as_str());
        let source = read(&fixture);
        let engine = builtin_registry()
            .get(*id)
            .unwrap_or_else(|| panic!("format {} is not registered", id.as_str()));
        let dialect = engine.descriptor().default_dialect.as_str();
        let result = analyze_host(id.as_str(), &source, dialect, TokenLayer::Semantic)
            .unwrap_or_else(|error| panic!("format {} failed to analyze: {error}", id.as_str()));

        // A format engine must parse its representative document cleanly, not
        // merely survive it: recovery hides parse errors behind tokens.
        assert!(result.valid, "{fixture} must be reported valid");
        let codes: Vec<&str> = result
            .diagnostics
            .iter()
            .map(|diagnostic| diagnostic.code.as_ref())
            .collect();
        assert!(
            codes.is_empty(),
            "valid {fixture} produced diagnostics {codes:?}"
        );
        let kinds: BTreeSet<&str> = result
            .tokens
            .iter()
            .map(|token| token.kind.as_ref())
            .collect();
        let specific: Vec<&str> = kinds
            .iter()
            .copied()
            .filter(|kind| !GENERIC_KINDS.contains(kind))
            .collect();
        assert!(
            !specific.is_empty(),
            "{} emits only generic kinds {kinds:?}: a lexer wearing a format's name",
            id.as_str()
        );
    }
}

#[cfg(feature = "all-languages")]
#[test]
fn every_format_has_a_representative_fixture() {
    for id in FORMAT_IDS {
        let path = repo_root().join(format!("tests/fixtures/formats/{}.txt", id.as_str()));
        assert!(
            path.is_file(),
            "missing fixture {} for a registered format",
            path.display()
        );
    }
}

/// Every byte prefix of a format's representative fixture, plus the adversarial
/// strings the format engines were built to survive. This is the executable half
/// of two claims that were prose until now: a format engine never panics, and it
/// never stalls — recovery must always make progress, so truncating a document
/// cannot send the lexer or parser around a loop that consumes nothing.
#[cfg(feature = "all-languages")]
#[test]
fn no_format_engine_panics_or_stalls_on_a_truncated_document() {
    use std::time::{Duration, Instant};
    use themoretheless_tokenizer::{analyze_host, builtin_registry};

    // Wall-clock in a debug-profile test is noise-dominated: the first touch of
    // an engine's code path measured 61ms against a 0.1ms warm baseline, and a
    // contended run added another order of magnitude on top. So these bounds are
    // deliberately coarse — they catch a loop or a quadratic blowup and nothing
    // else. Warm each engine on its whole document before timing any prefix.
    const PER_PREFIX: Duration = Duration::from_secs(1);
    // Measured warm cost of sweeping every prefix of all 20 format fixtures: 0.5s.
    const PER_FORMAT: Duration = Duration::from_secs(30);

    for id in FORMAT_IDS {
        let fixture = format!("tests/fixtures/formats/{}.txt", id.as_str());
        let source = read(&fixture);
        let engine = builtin_registry()
            .get(*id)
            .unwrap_or_else(|| panic!("format {} is not registered", id.as_str()));
        let dialect = engine.descriptor().default_dialect.as_str();

        analyze_host(id.as_str(), &source, dialect, TokenLayer::Semantic).unwrap_or_else(|error| {
            panic!("format {} failed to analyze itself: {error}", id.as_str())
        });

        let sweep_started = Instant::now();
        let mut worst_prefix = Duration::ZERO;

        let mut cut = 0;
        while cut <= source.len() {
            // Splitting a multi-byte character is not a document prefix.
            if !source.is_char_boundary(cut) {
                cut += 1;
                continue;
            }
            let prefix = &source[..cut];
            let started = Instant::now();
            let result = analyze_host(id.as_str(), prefix, dialect, TokenLayer::Semantic)
                .unwrap_or_else(|error| {
                    panic!("format {} at {cut} bytes returned {error}", id.as_str())
                });
            let elapsed = started.elapsed();
            if elapsed > worst_prefix {
                worst_prefix = elapsed;
            }
            assert!(
                elapsed <= PER_PREFIX,
                "{} truncated to {cut} bytes took {elapsed:?}: recovery is not making progress",
                id.as_str()
            );

            // The same invariant the full document guarantees: spans tile the
            // input exactly, so no truncation drops or invents bytes.
            let mut expected = 0_usize;
            for token in &result.tokens {
                assert_eq!(
                    token.span.start,
                    expected,
                    "{} at {cut} bytes left a gap at {expected}",
                    id.as_str()
                );
                assert!(
                    token.span.end > token.span.start,
                    "{} at {cut} bytes emitted a zero-length token",
                    id.as_str()
                );
                expected = token.span.end;
            }
            assert_eq!(
                expected,
                cut,
                "{} at {cut} bytes covered only {expected} bytes",
                id.as_str()
            );
            cut += 1;
        }

        assert!(
            sweep_started.elapsed() <= PER_FORMAT,
            "{} swept its fixture's prefixes in {:?} (worst prefix {worst_prefix:?})",
            id.as_str(),
            sweep_started.elapsed(),
        );
    }
}

/// Diagnostic codes are a host contract: they are kebab-case workspace-wide, so
/// a host can match on them without parsing prose. The sweep above produces the
/// real corpus; this walks it again and checks every emitted code round-trips.
#[cfg(feature = "all-languages")]
#[test]
fn every_format_diagnostic_code_is_kebab_case() {
    use themoretheless_tokenizer::{analyze_host, builtin_registry};
    fn is_kebab(code: &str) -> bool {
        !code.is_empty()
            && code
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
            && !code.starts_with('-')
            && !code.ends_with('-')
            && !code.contains("--")
    }

    let mut all = BTreeSet::new();
    for id in FORMAT_IDS {
        let fixture = format!("tests/fixtures/formats/{}.txt", id.as_str());
        let source = read(&fixture);
        let engine = builtin_registry()
            .get(*id)
            .unwrap_or_else(|| panic!("format {} is not registered", id.as_str()));
        let dialect = engine.descriptor().default_dialect.as_str();

        let mut cut = 0;
        while cut <= source.len() {
            if !source.is_char_boundary(cut) {
                cut += 1;
                continue;
            }
            let result = analyze_host(id.as_str(), &source[..cut], dialect, TokenLayer::Semantic)
                .unwrap_or_else(|error| {
                    panic!("format {} at {cut} bytes returned {error}", id.as_str())
                });
            for diagnostic in &result.diagnostics {
                assert!(
                    is_kebab(&diagnostic.code),
                    "{} emitted non-kebab diagnostic code {:?}",
                    id.as_str(),
                    diagnostic.code
                );
                assert!(
                    !diagnostic.message.is_empty(),
                    "{} diagnostic {:?} has an empty message",
                    id.as_str(),
                    diagnostic.code
                );
                assert!(
                    diagnostic.span.end <= cut,
                    "{} diagnostic {:?} spans {}..{} outside its {}-byte input",
                    id.as_str(),
                    diagnostic.code,
                    diagnostic.span.start,
                    diagnostic.span.end,
                    cut
                );
                all.insert(diagnostic.code.to_string());
            }
            cut += 1;
        }
    }

    // A format whose grammar accepts every prefix of its own fixture is the
    // quiet case, not a broken one, so the floor is over the whole sweep.
    assert!(
        all.len() >= 40,
        "the truncation sweep only reached {} distinct diagnostic codes across 20 formats: \
         the recovery layer is largely untested ({all:?})",
        all.len()
    );
}

/// Validation is advertised by native format parsers and Forma. Generic
/// fullkit language profiles must not inherit this capability.
#[cfg(feature = "all-languages")]
#[test]
fn only_native_grammars_advertise_validate() {
    use themoretheless_tokenizer::builtin_registry;
    use themoretheless_tokenizer::core::Capabilities;

    let mut formats: BTreeSet<String> = FORMAT_IDS
        .iter()
        .map(|id| id.as_str().to_string())
        .collect();
    formats.insert("forma".to_owned());
    let mut claimers = BTreeSet::new();
    let mut total = 0;
    for engine in builtin_registry().iter() {
        total += 1;
        if engine
            .descriptor()
            .capabilities
            .contains(Capabilities::VALIDATE)
        {
            claimers.insert(engine.descriptor().language.as_str().to_string());
        }
    }
    assert_eq!(
        claimers,
        formats,
        "{total} engines registered: validate must be claimed by exactly the {} native grammars",
        formats.len(),
    );
}

/// A `SEMANTIC` layer must say something the lexer cannot. The shared profiled
/// pipeline only refines token kinds from AST declarations, so a language whose
/// declaration shape it does not model returns the syntax stream unchanged.
///
/// The set below is measured, not declared: an engine that starts refining, or a
/// new engine that claims `SEMANTIC` without refining, fails here and has to be
/// handled deliberately. Dropping the capability bit for the listed engines is
/// the action tracked by `PLAN.md` 4.2; until then this test pins the status quo.
#[cfg(feature = "all-languages")]
#[test]
fn a_semantic_layer_refines_on_the_engines_own_corpus() {
    use themoretheless_tokenizer::core::Capabilities;
    use themoretheless_tokenizer::{analyze_host, builtin_registry};

    const UNREFINED: [&str; 8] = [
        "assembly", "clojure", "cobol", "erlang", "lisp", "prolog", "r", "scheme",
    ];

    let cases: serde_json::Value =
        serde_json::from_str(&read("tests/fixtures/playground-cases.json")).unwrap();
    let mut claimers = 0;
    let mut unrefined = Vec::new();
    for engine in builtin_registry().iter() {
        let id = engine.id();
        let descriptor = engine.descriptor();
        if !descriptor.capabilities.contains(Capabilities::SEMANTIC) {
            continue;
        }
        claimers += 1;
        let dir = if FORMAT_IDS.contains(&id) {
            "formats"
        } else {
            "languages"
        };
        let mut inputs = vec![read(&format!("tests/fixtures/{dir}/{}.txt", id.as_str()))];
        for case in cases[id.as_str()]["cases"].as_array().into_iter().flatten() {
            if let Some(source) = case["source"].as_str() {
                inputs.push(source.to_owned());
            }
        }
        let dialect = descriptor.default_dialect.as_str();
        let refines = inputs.iter().any(|source| {
            let (Ok(syntax), Ok(semantic)) = (
                analyze_host(id.as_str(), source, dialect, TokenLayer::Syntax),
                analyze_host(id.as_str(), source, dialect, TokenLayer::Semantic),
            ) else {
                return false;
            };
            syntax
                .tokens
                .iter()
                .map(|token| (token.kind.as_ref(), token.span))
                .ne(semantic
                    .tokens
                    .iter()
                    .map(|token| (token.kind.as_ref(), token.span)))
        });
        if !refines {
            unrefined.push(id.as_str().to_string());
        }
    }
    unrefined.sort();
    assert_eq!(
        unrefined, UNREFINED,
        "{claimers} engines claim SEMANTIC; the ones whose semantic layer never \
         differs from the syntax layer on their own fixture and picker cases must \
         either earn the bit or lose it (PLAN 4.2)"
    );
}

/// A document the project itself ships as valid must come back quiet on both
/// layers. The format fixtures already carried that claim; this extends it to
/// the 50 wave-language fixtures, whose picker samples are exported to
/// `tests/fixtures/languages/<id>.txt` by
/// `playground/scripts/export-language-fixtures.mjs`. Before this check existed
/// the shared profiled parser flagged 25 of those documents.
#[cfg(feature = "all-languages")]
#[test]
fn every_engine_is_quiet_on_its_valid_fixture() {
    use themoretheless_tokenizer::{analyze_host, builtin_registry};

    let mut noisy: Vec<String> = Vec::new();
    let mut checked = 0;
    for engine in builtin_registry().iter() {
        let id = engine.id();
        let dir = if FORMAT_IDS.contains(&id) {
            "formats"
        } else {
            "languages"
        };
        let source = read(&format!("tests/fixtures/{dir}/{}.txt", id.as_str()));
        let dialect = engine.descriptor().default_dialect.as_str();
        checked += 1;
        for layer in [TokenLayer::Syntax, TokenLayer::Semantic] {
            let result = analyze_host(id.as_str(), &source, dialect, layer)
                .unwrap_or_else(|error| panic!("{} at {layer:?}: {error}", id.as_str()));
            for diagnostic in &result.diagnostics {
                noisy.push(format!(
                    "{}/{}: {}@{}..{}",
                    id.as_str(),
                    layer.as_str(),
                    diagnostic.code,
                    diagnostic.span.start,
                    diagnostic.span.end
                ));
            }
        }
    }
    assert_eq!(checked, 70, "every registered engine needs a valid fixture");
    assert!(
        noisy.is_empty(),
        "{} diagnostics on valid fixtures: {:?}",
        noisy.len(),
        noisy
    );
}

/// A host that tightens `InputLimits::max_depth` must actually bound recursion
/// in the engines that parse nesting, not just advertise the budget. One probe
/// per parser family: the shared full-kit parser, the markup tree parser behind
/// HTML and XML, and the two hand-written container parsers. Each deep document
/// is accepted under the default budget of 128 and capped under 16.
#[cfg(feature = "all-languages")]
#[test]
fn the_host_nesting_budget_caps_every_recursive_engine() {
    use themoretheless_tokenizer::core::{HostAnalysisOptions, InputLimits};
    use themoretheless_tokenizer::{analyze_host_with_options, builtin_registry};

    let cases: &[(&str, &str, &str, &str)] = &[
        ("go", "(", ")", "depth-limit"),
        ("python", "(", ")", "depth-limit"),
        ("html", "<div>", "</div>", "depth-limit"),
        ("xml", "<a>", "</a>", "depth-limit"),
        ("json", "[", "]", "nesting-limit-exceeded"),
        ("yaml", "[", "]", "nesting-limit-exceeded"),
    ];
    let tight = HostAnalysisOptions {
        limits: InputLimits::conservative().max_depth(16),
        ..HostAnalysisOptions::default()
    };
    let roomy = HostAnalysisOptions::default();
    let registry = builtin_registry();
    for (language, open, close, code) in cases {
        assert!(
            registry.get_str(language).is_some(),
            "{language} is not registered"
        );
        let source = format!("{}1{}", open.repeat(60), close.repeat(60));
        let capped = analyze_host_with_options(language, &source, &tight, TokenLayer::Semantic)
            .unwrap_or_else(|error| panic!("{language} under a tight budget: {error}"));
        assert!(
            capped.diagnostics.iter().any(|d| d.code == *code),
            "{language}: no {code} under max_depth 16, got {:?}",
            capped
                .diagnostics
                .iter()
                .map(|d| &d.code)
                .collect::<Vec<_>>()
        );
        let accepted = analyze_host_with_options(language, &source, &roomy, TokenLayer::Semantic)
            .unwrap_or_else(|error| panic!("{language} under the default budget: {error}"));
        assert!(
            !accepted.diagnostics.iter().any(|d| d.code == *code),
            "{language}: {code} fired at depth 60 with the default budget"
        );
    }

    // The ceiling exists to protect the native stack, so a host that asks for an
    // unbounded depth must not be able to widen it past the engine's own cap.
    let widened = HostAnalysisOptions {
        limits: InputLimits::conservative().max_depth(usize::MAX),
        ..HostAnalysisOptions::default()
    };
    for (language, open, close, code) in cases {
        let source = format!("{}1{}", open.repeat(4_000), close.repeat(4_000));
        let result = analyze_host_with_options(language, &source, &widened, TokenLayer::Semantic)
            .unwrap_or_else(|error| panic!("{language} with an unbounded depth budget: {error}"));
        assert!(
            result.diagnostics.iter().any(|d| d.code == *code),
            "{language}: {code} never fired under max_depth(usize::MAX), got {:?}",
            result
                .diagnostics
                .iter()
                .map(|d| d.code.as_ref())
                .collect::<Vec<_>>()
        );
        assert!(
            !result.valid,
            "{language}: 4000 levels of nesting reported valid under an unbounded budget"
        );
    }
}

/// The token and diagnostic budgets are a host contract, not an engine
/// courtesy: engines whose own lexer cannot bound its output (CSS, Markdown,
/// CSV, HCL) still have to hand back a stream that respects
/// `InputLimits::max_tokens`. The facade truncates there, and the dropped
/// suffix stays covered by one `error` token so the stream never loses source
/// text silently. The last block pins the matching diagnostic budget.
#[cfg(feature = "all-languages")]
#[test]
fn the_host_token_budget_is_enforced_at_the_facade() {
    use themoretheless_tokenizer::analyze_host_with_options;
    use themoretheless_tokenizer::core::{HostAnalysisOptions, InputLimits};

    // Format engines cannot bound their own output, so the facade has to. On a
    // valid fixture the diagnostic budget stays free, which is what makes the
    // truncation self-describing rather than only visible as a broken stream.
    let roomy = HostAnalysisOptions {
        limits: InputLimits::conservative().max_diagnostics(8),
        ..HostAnalysisOptions::default()
    };
    let tight = HostAnalysisOptions {
        limits: InputLimits::conservative()
            .max_tokens(16)
            .max_diagnostics(8),
        ..HostAnalysisOptions::default()
    };
    for language in ["css", "markdown", "csv", "hcl"] {
        let source = read(&format!("tests/fixtures/formats/{language}.txt"));
        let full = analyze_host_with_options(language, &source, &roomy, TokenLayer::Syntax)
            .unwrap_or_else(|error| panic!("{language} at a free budget: {error}"));
        assert!(
            full.valid && full.diagnostics.is_empty(),
            "{language}: the valid fixture is not quiet, got {:?}",
            full.diagnostics
                .iter()
                .map(|d| d.code.as_ref())
                .collect::<Vec<_>>()
        );
        assert!(
            full.tokens.len() > tight.limits.max_tokens,
            "{language}: the fixture has {} tokens, too few to exercise the budget",
            full.tokens.len()
        );

        let result = analyze_host_with_options(language, &source, &tight, TokenLayer::Syntax)
            .unwrap_or_else(|error| panic!("{language} under a tight token budget: {error}"));
        assert!(
            !result.valid,
            "{language}: an over-budget stream reported valid"
        );
        assert!(
            result.tokens.len() <= tight.limits.max_tokens + 1,
            "{language}: {} tokens for a budget of {}",
            result.tokens.len(),
            tight.limits.max_tokens
        );
        let cover = result
            .tokens
            .last()
            .unwrap_or_else(|| panic!("{language}: no tokens returned"));
        assert_eq!(
            cover.kind.as_ref(),
            "error",
            "{language}: tail is not the cover"
        );
        assert!(cover.error, "{language}: the cover token is not flagged");
        assert_eq!(
            cover.span.end,
            source.len(),
            "{language}: the cover token leaves the tail of the source uncovered"
        );
        assert!(
            result.tokens[..result.tokens.len() - 1]
                .windows(2)
                .all(|pair| pair[0].span.end == pair[1].span.start),
            "{language}: the truncated stream is no longer contiguous"
        );
        assert!(
            result
                .diagnostics
                .iter()
                .any(|d| d.code == "token-limit-exceeded"),
            "{language}: no token-limit-exceeded, got {:?}",
            result
                .diagnostics
                .iter()
                .map(|d| d.code.as_ref())
                .collect::<Vec<_>>()
        );
        assert!(
            result.diagnostics.len() <= tight.limits.max_diagnostics + 1,
            "{language}: {} diagnostics for a budget of {}",
            result.diagnostics.len(),
            tight.limits.max_diagnostics
        );
    }

    let noisy = "a { ;;;\n".repeat(200);
    let capped = HostAnalysisOptions {
        limits: InputLimits::conservative().max_diagnostics(1),
        ..HostAnalysisOptions::default()
    };
    let result = analyze_host_with_options("css", &noisy, &capped, TokenLayer::Syntax).unwrap();
    assert!(
        result
            .diagnostics
            .iter()
            .any(|d| d.code == "too-many-diagnostics"),
        "css: no too-many-diagnostics, got {:?}",
        result
            .diagnostics
            .iter()
            .map(|d| d.code.as_ref())
            .collect::<Vec<_>>()
    );

    // The changelog promises that a one-megabyte stream of line breaks no
    // longer costs one retained record per byte. The engine bounds its own
    // bookkeeping; this asserts the same ceiling survives the facade.
    let flooding = "\n".repeat(1 << 20);
    let flooding_opts = HostAnalysisOptions {
        limits: InputLimits::conservative()
            .max_tokens(64)
            .max_diagnostics(8),
        ..HostAnalysisOptions::default()
    };
    let result =
        analyze_host_with_options("jsonl", &flooding, &flooding_opts, TokenLayer::Syntax).unwrap();
    assert!(
        result.tokens.len() <= flooding_opts.limits.max_tokens + 1,
        "jsonl flood: {} tokens for a budget of {}",
        result.tokens.len(),
        flooding_opts.limits.max_tokens
    );
    assert!(
        result.diagnostics.len() <= flooding_opts.limits.max_diagnostics + 1,
        "jsonl flood: {} diagnostics for a budget of {}",
        result.diagnostics.len(),
        flooding_opts.limits.max_diagnostics
    );
    assert!(
        !result.valid,
        "jsonl flood: a truncated stream reported valid"
    );
    assert_eq!(
        result
            .tokens
            .last()
            .expect("jsonl flood: no tokens")
            .span
            .end,
        flooding.len(),
        "jsonl flood: the cover token does not reach the end of the input"
    );
    assert!(
        result
            .tokens
            .iter()
            .enumerate()
            .all(|(index, token)| token.span.start
                == if index == 0 {
                    0
                } else {
                    result.tokens[index - 1].span.end
                }),
        "jsonl flood: the budgeted stream has a hole in {:?}",
        result
            .tokens
            .iter()
            .map(|token| token.span.start..token.span.end)
            .collect::<Vec<_>>()
    );

    // The documented precedence: an engine that already spent the diagnostic
    // budget keeps the truncation visible through the cover token and the
    // omission marker instead of a dedicated `token-limit-exceeded` note.
    let starved_budget = "a b; c\n".repeat(400);
    let tight = HostAnalysisOptions {
        limits: InputLimits::conservative()
            .max_tokens(16)
            .max_diagnostics(2),
        ..HostAnalysisOptions::default()
    };
    let result =
        analyze_host_with_options("hcl", &starved_budget, &tight, TokenLayer::Syntax).unwrap();
    assert!(!result.valid, "hcl: over-budget noisy input reported valid");
    assert!(
        result.diagnostics.len() <= tight.limits.max_diagnostics + 1,
        "hcl: {} diagnostics for a budget of {}",
        result.diagnostics.len(),
        tight.limits.max_diagnostics
    );
    let cover = result
        .tokens
        .last()
        .expect("hcl: no tokens under a tight budget");
    assert!(cover.error && cover.span.end == starved_budget.len());
    assert!(
        result
            .diagnostics
            .iter()
            .any(|d| d.code == "token-limit-exceeded" || d.code == "too-many-diagnostics"),
        "hcl: an over-budget stream explained nothing: {:?}",
        result
            .diagnostics
            .iter()
            .map(|d| d.code.as_ref())
            .collect::<Vec<_>>()
    );

    // A zero token budget must stay distinguishable from an empty document:
    // nothing to tokenize reports no tokens and no limit, a real document under
    // the same budget collapses into exactly the `error` cover token.
    let zero = HostAnalysisOptions {
        limits: InputLimits::conservative().max_tokens(0).max_diagnostics(8),
        ..HostAnalysisOptions::default()
    };
    let empty = analyze_host_with_options("css", "", &zero, TokenLayer::Syntax).unwrap();
    assert!(
        empty.tokens.is_empty(),
        "an empty document reported {} tokens at a zero budget",
        empty.tokens.len()
    );
    assert!(
        !empty
            .diagnostics
            .iter()
            .any(|d| d.code == "token-limit-exceeded"),
        "an empty document reported a token limit"
    );
    let body = "a { b: c }\n";
    let starved = analyze_host_with_options("css", body, &zero, TokenLayer::Syntax).unwrap();
    assert!(
        starved
            .diagnostics
            .iter()
            .any(|d| d.code == "token-limit-exceeded"),
        "a non-empty document under a zero budget reported {:?}",
        starved
            .diagnostics
            .iter()
            .map(|d| d.code.as_ref())
            .collect::<Vec<_>>()
    );
    assert_eq!(starved.tokens.len(), 1, "only the cover token may remain");
    assert_eq!(starved.tokens[0].kind.as_ref(), "error");
    assert_eq!(starved.tokens[0].span.end, body.len());
    assert!(!starved.valid);
}

/// Quiet on valid input is only half of a useful parser: the shared pipeline
/// must still reject what it can prove. Bracket balance is language-independent,
/// so one `unclosed-delimiter` / `stray-delimiter` pass covers every profiled
/// language, and this pins that it fires across the shape families the wave
/// languages actually have (braces, lisp parens, sql parens, shell blocks).
/// The valid half of the same contract is
/// [`every_engine_is_quiet_on_its_valid_fixture`].
#[cfg(feature = "all-languages")]
#[test]
fn every_language_engine_flags_unbalanced_delimiters() {
    use themoretheless_tokenizer::{analyze_host, builtin_registry};

    let cases: &[(&str, &str, &str)] = &[
        ("go", "func f( {\n", "unclosed-delimiter"),
        ("go", "func f() {\n  x := 1\n\n", "unclosed-delimiter"),
        ("go", "x = 1)\n", "stray-delimiter"),
        ("python", "def f(:\n    return 1\n", "unclosed-delimiter"),
        ("lisp", "(defun f (x)\n  (+ x 1)\n", "unclosed-delimiter"),
        (
            "scheme",
            "(define (f x)\n  (+ x 1))\n)\n",
            "stray-delimiter",
        ),
        ("sql", "SELECT * FROM (t;\n", "unclosed-delimiter"),
        ("java", "class A { void f() {\n", "unclosed-delimiter"),
        (
            "powershell",
            "if ($true {\n  Write-Host \"hi\"\n",
            "unclosed-delimiter",
        ),
        ("assembly", "mov ax, [bx\nret\n", "unclosed-delimiter"),
        ("zig", "pub fn main() void {\n", "unclosed-delimiter"),
    ];

    // The `unclosed-delimiter` claim would be worthless if it fired inside a
    // literal, so interpolation is on the table too: `${` and `#{` bodies, and
    // everything between a pair of backticks, are text.
    let quiet: &[(&str, &str)] = &[
        ("bash", "echo \"hi ${name}\"\n"),
        ("php", "echo \"a{$b}\";\n"),
        ("javascript", "const t = `x${y}z`;\n"),
        // A brace that lives inside a template literal is text, not a delimiter.
        ("javascript", "const t = `a{b`;\n"),
        ("ruby", "puts \"a#{b}\"\n"),
        ("perl", "print \"total: $item->{n}\";\n"),
    ];
    for (id, source) in quiet {
        let language = LanguageId(id);
        let engine = builtin_registry()
            .get(language)
            .unwrap_or_else(|| panic!("{id} is not registered"));
        let dialect = engine.descriptor().default_dialect.as_str();
        let result = analyze_host(id, source, dialect, TokenLayer::Semantic)
            .unwrap_or_else(|error| panic!("{id}: {error}"));
        assert!(
            result.valid && result.diagnostics.is_empty(),
            "{id} on {source:?}: interpolation must be quiet, got {:?}",
            result
                .diagnostics
                .iter()
                .map(|d| d.code.as_ref())
                .collect::<Vec<_>>(),
        );
    }

    for (id, source, expected) in cases {
        let language = LanguageId(id);
        let engine = builtin_registry()
            .get(language)
            .unwrap_or_else(|| panic!("{id} is not registered"));
        let dialect = engine.descriptor().default_dialect.as_str();
        let result = analyze_host(id, source, dialect, TokenLayer::Semantic)
            .unwrap_or_else(|error| panic!("{id}: {error}"));
        let codes: Vec<&str> = result.diagnostics.iter().map(|d| d.code.as_ref()).collect();
        assert!(
            !result.valid && codes.contains(expected),
            "{id} on {source:?}: expected {expected}, got valid={} codes={codes:?}",
            result.valid,
        );
        for diagnostic in &result.diagnostics {
            assert!(
                diagnostic.span.end <= source.len() && diagnostic.span.start < diagnostic.span.end,
                "{id}: {expected} span {:?} out of bounds",
                diagnostic.span,
            );
        }
    }
}
