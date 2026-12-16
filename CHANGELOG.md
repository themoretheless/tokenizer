# Changelog

All notable changes to this project are documented in this file. The format is
based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and the
project follows [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [rush-v0.2.0] - 2026-12-17

### Added

- `rush-pkg` `0.2.0`: Git-native monorepo resolution, Sparse Registry (`RPKG1` + hash-chained transparency log), machine-checked SemVer (`surface.rs`), early-cutoff build cache (`cache.rs`), host capability filtering, and `release`/`build-plan`/`publish`/`registry verify` CLI.
- `rush_json` `0.2.0`: zero-allocation RFC 8259 JSON tape/reader/writer and async/parallel NDJSON library (`packages/rush-json`).
- `rush_lifecycle` `0.2.0`: `OnceCell<T>`, static/dynamic `Lazy`, thread-safe `SyncOnceInt`/`SyncOnceFloat`, and LIFO `Scope` + `Disposable` primitives (`packages/rush-lifecycle`).
- `rush_serde_codegen` `0.2.0`: compile-time serde codegen library and CLI (`packages/rush-serde-codegen`).
- `rush_yaml` `0.2.0`: YAML 1.2 parser/writer library and benchmarks for Rush (`packages/rush-yaml`).

### Changed

- Forma indexes scalar keys for `unique` and `groupBy` while retaining first-seen
  order. An evaluation now limits cumulative intermediate values to 524,288
  nodes and 8 MiB of UTF-8 strings and object keys.

- **Breaking:** `tokenizer-core` no longer exposes its full pipeline under
  `core::fullkit`. Lexing moved to `core::tokenization`, the AST and parser to
  `core::syntax`, the semantic projection to `core::semantic`, and the engine
  table and language profile to `core::engine` and `core::profile`. Every
  crate-root re-export keeps its name, and a hidden `core::fullkit` module
  re-exports the previous paths for existing consumers. `tokenizer-forma`
  mirrors the split as `frontend::syntax` and `frontend::tokenization` behind
  the unchanged `frontend` surface.

- The Playground shell is compiled from `playground/ui/Playground.ui` into one
  static layout per view by a Vite plugin, so the Forma component rather than
  the Vue template decides which panel a view mounts. The token table pages
  through every token instead of rendering only the first page, and the
  comparison output marks the tokens it leaves out.

- **Breaking:** Rush moved to a separate repository. This workspace no longer
  provides the Rush engine, its runtime, its Playground integration, or the
  `LanguageId::RUSH` identifier.
- Rush Bytecode `match` guards keep comparison-immediate instructions adjacent
  to `JumpIfFalse`, restoring fused jumps instead of executing a separate
  boolean check. Non-comparison guards still require an actual boolean.
- **Breaking (Rush, feature `vm`):** the `Value::BytecodeFunction`,
  `Value::BytecodeSequence` and `Value::BytecodeIterator` variants now hold
  engine-agnostic trait objects (`Rc<dyn NativeClosure>`,
  `Rc<dyn NativeSequence>`, `Rc<RefCell<dyn NativeIterator>>`) instead of the
  concrete VM types, and `Program::scalar_bytecode` is implemented in the
  `bytecode` module. This breaks the module cycle between the tree-walk
  runtime and the bytecode engine: the runtime substrate (`runtime`,
  `src/ops.rs`, `src/memory.rs`) no longer references `bytecode`, and the
  dependency direction is one-way. Consumers matching on or constructing these
  variants should go through the new `NativeClosure` / `NativeSequence` /
  `NativeIterator` traits; the concrete `BytecodeClosure`,
  `BytecodeSequence` and `BytecodeIterator` types remain public. A
  `module_acyclicity` test guards the boundary in CI.

### Added

- Static `unreachable-statement` lint in Rush analysis: statements that
  control flow cannot reach are reported after `return`, `break`, `continue`,
  endless `while true` loops without a reachable `break`, and `if`/`else`
  chains where every branch diverges. Hoisted `fn` / `struct` / `enum` /
  `import` declarations stay exempt because they still bind their names; the
  lint never rejects the program.
- Rush `??` coalescing operator: right-associative, binds looser than `||`,
  yields the payload of `Some` and evaluates the fallback only for `None`.
  A non-`Option` left operand is rejected by analysis (`coalesce-option-type`)
  and at runtime, an incompatible fallback is rejected as
  `coalesce-fallback-type`, and a known `Option[T] ?? T` narrows to `T`. The
  bytecode engine compiles it to a single `CoalesceSome` jump.
- Rush record field punning: `{ x, y }` in record literals and `{ ..base, x }`
  updates means `{ x: x, y: y }`, and `{ x, y }` in a destructuring pattern
  binds the matching fields. The formatter keeps the short form, and
  `rename_project_symbol` expands it to `key: new_name` or `new_name: value`
  depending on whether the renamed symbol is the record field or the local
  binding.
- Rush persistent state keeps `i64` precision: integral values exported by
  `export_state` deserialize back as `StateValue::Int` instead of widening to
  `Number`, so save/restore through the JSON bridge no longer loses large
  integer ids.
- Forma `#[sealed]` components (`sealed component` modifier or `#[sealed]`
  attribute): a property with a validated non-null default reads as non-null
  inside the component, and passing an explicit `null` from another checked
  component is an error. Open components keep the declared nullable type and
  the host null-override model.
- Forma built-in pure functions now come from one declarative table: the
  `PureFunction` enum makes the parser, the type checker and the evaluator
  share a single source for names and arities, and a consistency test runs
  every catalog entry through all three stages.
- Playground language cases live in `tests/fixtures/playground-cases.json`,
  shared by the Node suite and a new native bridge test that checks
  `expectValid`, expected token kinds, diagnostic budgets and lossless token
  rebuild through the real WASM entry point. The differential property sweep
  now covers every format engine in both token layers.
- Nesting ceilings hold against adversarial input, and the host budget is what
  enforces them. The shared full-kit parser stops recursing at the depth it is
  given (128 by default) and reports a single `depth-limit` diagnostic instead
  of growing the native stack; the markup tree parser does the same for HTML and
  XML. The HTML, XML and YAML host adapters now pass the caller's
  `InputLimits::max_depth` into the parser the way the JSON engine already did,
  so a host can tighten nesting for every language it loads. A host cannot widen
  it past the engine's own ceiling: the markup parser (HTML, XML) and the shared
  full-kit parser clamp the requested depth, so `max_depth(usize::MAX)` still
  stops at 128 levels with `depth-limit` instead of exhausting the native stack.
  Rush caps nested
  format-string interpolation with `format-depth-limit`, Forma bounds
  `if`/`for`/`match` nesting inside a node body as well as type annotations
  (a type nested more than 30 constructors deep is rejected), and the HCL
  lexer stops following nested `${...}` interpolations at 32 levels. Each
  ceiling is covered by a test on 2,000- to 5,000-deep input.

### Fixed

- The JSONL host reports an empty document at offset zero, including a
  truncation marker when the diagnostic budget is zero.

- The Forma host adapter reports checker diagnostics with their own severity.
  It classified errors by an `incompatible-`/`unknown-` prefix, so
  `invalid-range`, `out-of-range` and `missing-required-prop` reached hosts as
  warnings while the document stayed `valid: true`; warnings now keep their
  warning severity and a checker error marks the document invalid.
- Forma `#[sealed]` narrowing no longer depends on declaration order. A default
  that reads another prop (`prop b: String? = props.a`) was narrowed only when
  `a` happened to be declared first, so the same component accepted an explicit
  `null` in one order, rejected it in the other, and could report a false
  `incompatible-binding` for `props.b` inside the component. The narrowing set
  is now computed to a fixpoint before diagnostics are reported, and both
  orders produce the same result.
- Rush analysis shapes a chained member access in linear time. `shape()` for
  `ExprKind::Member` re-evaluated its object in four branches and `Call`
  re-shaped the first argument for `Some(x)`, so `p.a.a…` cost O(4^n): twelve
  levels took 52 s in `rush --check` and fourteen would have taken minutes.
  Each sub-expression is now shaped once; forty levels finish in about 20 ms
  and a regression test runs a forty-level chain through `analyze_calls`.
- `??` rejects a mismatched container fallback. `Some([1]) ?? 2`,
  `Some([1]) ?? "s"` and `Some({a: 1}) ?? [1]` passed analysis because a
  container payload has no concrete `Option[T]` for the typed check; the
  checker now compares the container kind and keeps widening fallbacks valid
  (`Some([1]) ?? [2]`, `Some({a: 1}) ?? {a: 2}`, unknown fallbacks).
- `packages/forma/LANGUAGE.md` no longer promises a static `unknown-forward`
  code the checker does not emit, and describes `forward props` as one-way:
  the parent type must fit the child, while a wider child contract is valid.
  A missing forwarded name is reported by component expansion as
  `unknown-property`.
- Incremental Rush evaluation keys cached lambda and function bodies by source
  identity as well as module and offset. REPL chunks restart spans at zero, so
  an older closure can no longer reuse a body from a different chunk.
- Every language adapter now applies the caller's token and diagnostic budgets
  in its raw `lex`, `semantic_tokens` and `diagnose` methods as well as through
  `tokenize_layer`: the format crates, URL, Rush, Forma and the shared full-kit
  engine share `capped_host_result`/`capped_host_diagnostics`. A host can no
  longer bypass `InputLimits` by calling the engine method directly, and a
  truncated token stream keeps its lossless cover.
- A persistent Rush arena counts a slot that was freed and reused inside one
  run once. `frame.cells` accumulated one stamp per allocation, so the final
  `live` and budget check could report two live cells for one survivor.
- The host layer dispatcher (`HostLanguage::tokenize_layer`, used by `Source`,
  `analyze_host*` and the playground bridge) applies `max_tokens` and
  `max_diagnostics` to every registered engine, including the format engines
  that build their `HostTokenization` directly. A truncated stream keeps its
  lossless cover through one trailing `error` token. JSON Lines also sizes its
  initial token vector from the output budget instead of the full
  pre-truncation count.
- Rush analysis accepts the runtime's list concatenation (`[1] + [2]`,
  `rows += [[i, j]]`) and unannotated functions that propagate `?`, and the
  tree-walk now executes list concatenation the shared evaluator and the
  Bytecode VM already supported. Both engines also bind destructured `fn` and
  lambda parameters, charge record keys and constant record literals, and check
  `collect`'s requested maximum before opening its source, so the same script
  now produces the same result or the same error on either engine. The
  `BytecodeProgram`/`evaluate_bytecode` entries still skip the call-pass
  analysis (only `Program::compile` runs it), so analysis-only rejections are
  narrower there; aligning them stays on the roadmap (PLAN.md §1.4). A
  mismatched fallback still reports `arithmetic-operands` for genuinely numeric
  operations.
- Rush analysis now applies the mutability rule to the whole lvalue path:
  `const record.x = 1`, `let list[0] = 1`, vector swizzles and parameter
  members report `immutable-binding` like the runtime and spec §3 do, instead
  of accepting the program in `--check` and trapping at run time.
- `??` uses the payload shape of `Some(x)` for static checking, so
  `Some("s") ?? 2` and `x ?? Some(1)` on `Option[T]` report
  `coalesce-fallback-type` instead of passing analysis and failing on the
  runtime annotation.
- Forma `forward` checks the parent prop's type against the child's expected
  type in the flowing direction (a wider child contract stays valid), and a
  sealed component's own instance props use the
  narrowed non-null type. A nullable parent prop can no longer feed a sealed
  child that reads it as non-null, and an explicit `null` on a sealed
  self-instance is rejected.
- `Source::errors` honours `InputLimits::max_diagnostics` and ends a truncated
  list with `too-many-diagnostics`, matching the `syntax`/`highlight` paths.
- The Bytecode VM charges builtin results to the cumulative allocation budget.
  `check_value_limits` only compared string and collection lengths, so
  `json_parse`, `json_stringify`, `split` and friends could allocate a payload
  past `ExecutionLimits::max_allocated_bytes` in the VM while the tree-walk
  runtime rejected the same script. The VM now charges the same fresh-storage
  amounts the tree-walk does and reports the shared `Host value nesting limit
  exceeded` text above the 128-level ceiling.
- A record literal with a duplicate key fails in both engines. The tree-walk
  runtime rejected `{a: 1, a: 2}` with `Duplicate record field`, while the VM
  built the record through `RecordMap::from_iter`, which silently kept the last
  value. `BuildRecord` now rejects the duplicate instead.
- `json_parse` measures object bodies against the caller's nesting ceiling. The
  recursive size check re-entered `host_value_size` for record fields, which
  reset the ceiling to the 64-level host budget, so an object-nested document
  between 65 and 128 levels failed where the equally deep array-nested one
  passed. Both now reach the depth the call site asks for.
- JSON Lines host tokenization stays lossless under a budget. The record loop
  stops at the line budget and drops records once the diagnostic budget is spent,
  which left source bytes covered by no token at all whenever the resulting
  stream still fitted in `max_tokens` — the facade cover token was only added on
  overflow. Every hole, interior or trailing, now becomes one `error` token, and
  the line-budget marker rounds its span up to a character boundary instead of
  splitting a multi-byte first character of the truncated line.
- The host facade now applies `InputLimits::max_tokens` and
  `max_diagnostics` to every registered engine, including the format engines
  that cannot bound their own output. A truncated stream keeps its lossless
  cover by ending in one `error` token, and a zero token budget is still
  distinguishable from an empty document.
- JSON Lines treats the input byte budget as a document budget, stops
  retaining invalid empty records once the diagnostic budget is exhausted and
  caps *retained* records/line breaks at the token budget. A one-megabyte
  stream of newlines still parses one line at a time — the scan stays linear,
  measured at about 150 ms — but no longer keeps one `Parse` per byte, and the
  host output is capped by the same token/diagnostic limits. A record whose
  messages do not fit the remaining budget now also ends the list with a
  `too-many-diagnostics` marker instead of dropping them silently.
- JSON5 strings now decode single quotes, `\xHH`, `\u{...}` and escaped line
  breaks instead of reporting `valid=true` with `decoded() == None`; the lexer
  accepts `\xHH` and `\0` in JSON5 mode. Single-quoted object keys are
  reachable through `Object::get`.
- Rush charges `json_parse`, `json_stringify` and bytecode-built values against
  `max_collection_items`, `max_string_bytes` and `max_allocated_bytes`, and
  `collect` respects the collection ceiling. Record literals detect duplicate
  keys with a hash set instead of a per-field linear scan.
- `InputLimits::max_input_bytes` saturates its derived AST budget, exact-zero
  numbers such as `0e5` convert to `Ok(0.0)` instead of `Underflow`, and JSON
  Lines no longer inherits the JSON5 BOM allowance through caller options.
- The JSON/JSON5, HCL, INI and TOML lexers no longer cut error-recovery spans
  through the middle of a multi-byte character, and the SRT lexer starts an
  unsigned cue identifier token at the identifier instead of the line head.
  Token streams stay lossless and diagnostic spans stay valid for the inputs
  the new cross-format property test generates.
- The Rush language specification and the Rush crate README no longer list
  mutual recursion, forward declarations and the `int` type as unsupported;
  all three are implemented in both evaluators and covered by tests.
- An unclosed HTML/XML comment that ends in the middle of a multi-byte
  character no longer splits the code point: the comment scanner advances by
  `char` length, so the following text token and its span stay valid and the
  stream stays lossless.
- Forma's hex-colour built-ins reject a non-ASCII argument as `invalid-color`
  instead of slicing the string at a byte length computed from it.
- YAML no longer spins on a mismatched flow closer. `{]`, `[}` and `{a: 1]`
  now report `expected-sequence-end` / `expected-mapping-end` and terminate,
  where the recovery loop could re-enter `skip_flow_junk` without consuming a
  token.
- A YAML block scalar with an explicit indentation indicator now counts from its
  parent node's column instead of the `|`/`>` header column, so `a: |2` and
  `- |2` both yield two-space content, as the specification requires.
- The bytecode VM requires `bool` wherever the tree-walk runtime does. Its
  branch opcodes and its shared `assert` builtin tested operands with truthiness,
  so `assert(1)`, `if 1 { … }`, `while 1 { … }`, `1 && true`, `true || 1`,
  `not 1` and a non-boolean match guard all executed there while the tree-walk
  rejected the same script with `Assertion condition must be a boolean`,
  `Condition must be boolean`, `Boolean operand required`,
  `Invalid unary operand` or `Match guard must be boolean`. Branching now checks
  the value type, `and`/`or` validate both operands and constant folding refuses
  a non-boolean operand instead of guessing, so the engines agree on the runtime
  result and wording. Sources with statically known conditions were already
  rejected before execution by the analyzer's `condition-type` diagnostic, which
  the runtime wording now matches.
- `sys.run` and `sys.pipeline` report the process timeout, the cancellation and
  the output byte limit as soon as one of them triggers. The wait loop joined the
  stdout, stderr and stdin helpers before returning the failure, and a descendant
  that left the process group keeps those pipes open, so the call returned only
  after that unrelated process finished: a pipeline with a detached sleeper that
  lives six seconds took six seconds under a 300 ms timeout. The helpers are left
  to finish on their own now.
- A non-fatal lint in an imported module no longer blocks the run. The module gate
  treated every recorded diagnostic as fatal, so `region-escape` — documented as a
  lint that leaves the program valid — rejected `import` of a module that the same
  program could run inline. Module interface diagnostics now carry fatal findings
  only.
- `rush --check` exits successfully for a program whose only findings are non-fatal
  lints, and the CLI prints each rendered diagnostic once per run. The command
  gathered the diagnostics of the name, call and host-call passes, failed on a
  non-empty list, and its output followed the lints the loader had already shown,
  so a documented `region-escape` lint looked like four errors. Failure now
  follows the analyser's validity, and every printer shares one set of rendered
  diagnostics.

## [0.8.0] - 2026-10-16

### Added

- Rush bytecode execution, functions, closures, user types, pattern matching,
  iteration, propagation, JSON support and region-backed values.
- Typed declarative models and incremental dependency updates.
- Native `sys` automation with bounded processes and pipelines, filesystem,
  environment, stdio, cancellation and per-command options.
- Nested field/index mutation for mutable Rush values with type checks.
- Rust/WASM Forma frontend and expanded expression and grammar support.

### Changed

- Split Rush analysis and runtime responsibilities into dedicated modules.
- Optimize workspace tokenization, execution and web bridge allocations.
- Update public Rush AST/runtime interfaces; consumers should recompile and
  adapt exhaustive matches when upgrading from 0.7.x.

### Limitations

- Native system services are unavailable in browser/WASM builds.
- Binary streams, background jobs and full Windows cancellation parity remain
  outside this release's system API.

## [0.7.0] - 2026-10-01

### Added

- Rush execution with closures, lazy collections, modules, typed host callbacks,
  cancellation, and persistent script instances.
- Vector, matrix, quaternion and angle operations, polygon and mesh generation,
  and SVG/OBJ export.
- Editor name resolution, completion and diagnostics using the host function
  catalog, plus isolated WASM execution in the playground.
- Fallible allocation for mutable-cell storage, reclamation queues, module caches,
  captured environments, cycle collector storage, and lazy sequence sources and stages.
- Regression coverage for allocation failures, nested imports, and cycles through
  host-cloned sequences, with targeted Miri and AddressSanitizer checks.
- Rush `analyze` / `analyze_with` APIs for scoped duplicate declarations and immutable binding assignments, with bounded diagnostics.

### Limitations

- General live-heap limiting remains unfinished. Retained instance data checks
  do not bound transient allocations, ASTs, native callbacks or process RSS.
- The managed-value storage and bytecode experiments remain prototypes.

### Changed

- Rush now has a dedicated lexer, recovering parser and syntax validation.
  Blocks respect indentation/newlines; functions preserve signatures, loops
  preserve bindings, and pipelines/match expressions have explicit AST nodes.
  **API change:** `rush::parse` returns Rush's own `Parse`, `StmtKind` and
  `ExprKind`, replacing the generic fullkit AST. See the Rush README.
- Rush diagnostics now cover missing expressions, malformed blocks and invalid
  control-flow placement, and respect host analysis limits. Both token layers
  report the same syntax validity. Reserved async syntax is rejected; imports use the host module resolver.

## [0.6.0]

Changes already included in the v0.6.0 Git release; Cargo package versions
are synchronized with Git releases starting at 0.7.0.

### Added

- Format family as first-class core data: `core::family` (`Family`,
  `FORMAT_IDS`, `TOP20_IDS`, `NEXT20_IDS`, `Preset`, `presets_of`) plus a
  `formats` cargo feature; registry presets are derived from these tables.
- `catalog()` endpoint (bin `--catalog`, WASM `wasm_catalog`, dev
  `/api/catalog`) exposing per-engine family, presets, dialects, extensions
  and capabilities so the playground consumes registry truth, not restated lists.
- Playground presets (top20 / next20 / formats), two-in-one compare view with a
  KIND DIFF pane, and a measured engine-depth matrix with batch run.
- TOML and YAML host adapters now emit their own spec vocabularies
  (`bare-key`, `plain-scalar`, `value-indicator`, …) instead of collapsing into
  the generic core syntax kinds, so format-specific tokens reach the UI.
- `markdown` and `css` are now hand-written recovering format engines with
  their own `SyntaxKind` vocabularies (34 kinds each) instead of generic
  fullkit wrappers: measured format-specific kinds went 0 -> 8 (markdown) and
  0 -> 7 (css), and spurious "unexpected token" diagnostics on *valid*
  documents went 9 -> 0 and 3 -> 0. Both advertise honest `LEX|PARSE|SEMANTIC|VALIDATE`.
- Formats batch 1: `json5`, `jsonl`, `csv` and `tsv` join the format family,
  taking `FORMAT_IDS` / the `formats` feature from 8 ids to 12 and the
  playground picker from 57 to 61 engines.
  - `tokenizer-csv` (new crate) is one delimiter-parameterised engine: RFC 4180
    quoting with embedded delimiters and CRLF, `header-field` / `quoted-field` /
    `integer-field` / `decimal-field` / `boolean-field` / `quote` /
    `escaped-quote` / `delimiter` / `record-break` kinds, and `ragged-row`,
    `unclosed-quote` and `text-after-closing-quote` recovery. Measured on its
    fixture: 9 format-specific kinds for csv, 7 for tsv, 0 diagnostics.
    `tsv` is a cargo alias of `csv`, so four ids cost one new crate.
  - `json5` and `jsonl` extend `tokenizer-json` instead of duplicating its
    4,574-line engine: JSON5 adds lexer/parser options (bare-word keys,
    single-quoted strings, hex and point-padded numbers, `Infinity`/`NaN`,
    trailing commas, string line continuations) and JSONL adds a strict
    per-line record framer whose `record-break` spans have no JSON analogue.
    Measured on their fixtures: 13 and 9 format-specific kinds, 0 diagnostics.
    Both collapse keys to `property` on the semantic layer and name how each key
    was written (`quoted-key`, `single-quoted-key`, `unquoted-key`) on syntax.
- Formats batch 2: `logfmt`, `ini` and `properties` join the format family,
  taking `FORMAT_IDS` / the `formats` feature from 12 ids to 15 and the
  playground picker from 61 to 64 engines.
  - `tokenizer-logfmt` (new crate) is a `key=value` record engine: `key`,
    `separator`, `bare-value`, `quoted-value`, `escaped-char`, `flag-key`,
    `record-break` on the lex layer plus `empty-value`, `integer-value`,
    `float-value`, `boolean-value` and `null-value` on the semantic layer, with
    `unterminated-value`, `missing-key` and `unexpected-token` recovery.
    Measured on its fixture: 8 format-specific kinds, 0 diagnostics.
  - `tokenizer-ini` (new crate) is one dialect-parameterised engine behind two
    hosts: INI gets sections, `;`/`#` comments, quoted spans and indented
    continuation lines; `.properties` gets `#`/`!` comments, `:`/whitespace
    separators, escape sequences and backslash joins. Its vocabulary is
    `section-marker`, `section-name`, `key`, `separator`, `value`, `quote`,
    `padding`, `escape-sequence`, `line-continuation`, `record-break`, retagged
    to `integer-value` / `decimal-value` / `boolean-value` when a value token
    covers its entry's whole value. Measured on the fixtures: 11 specific kinds
    for ini, 10 for properties, 0 diagnostics. `properties` is a cargo alias of
    `ini`, so two ids cost one new crate.
- Formats batch 3 closes the top-20 formats goal: `hcl`, `edn`, `srt`, `vtt` and
  `ics` join the family, taking `FORMAT_IDS` / the `formats` feature from 15 ids
  to the full 20 and the playground picker from 64 to 69 engines. `core::family`
  gains a count test so the preset cannot silently drift below 20 again.
  - `tokenizer-hcl` (new crate, 2.2k lines) is a config-as-code engine: nested
    blocks with labels, `attribute = value`, heredocs (`<<EOT` / `<<-EOT`),
    `${}` interpolation, ternaries, `#`/`//`/`/* */` comments. 18 lex kinds and
    21 semantic kinds — `block-type`, `block-label`, `attribute-name`,
    `heredoc-open`/`heredoc-body`/`heredoc-close`, `interpolation`, `escape` —
    with 9 kebab-case recovery codes. Measured on its fixture: 14
    format-specific kinds, 0 diagnostics.
  - `tokenizer-edn` (new crate, 3.5k lines) is a Clojure reader: collections
    `()` `[]` `{}` `#{}`, symbols and namespaced symbols/keywords, tagged
    values `#inst`/`#uuid`/`#my/tag`/`#B`, `#_` discard, radix integers,
    ratios, bigints, chars, special numbers. 33 lex kinds and 41 semantic kinds
    (31 outside the generic vocabulary) with 18 recovery codes. Measured on its
    fixture: 31 format-specific kinds, 0 diagnostics.
  - `tokenizer-srt` (new crate, 3.9k lines) is one timed-text engine behind two
    hosts: SubRip and WebVTT share the cue-block lexer and parser, and
    `Dialect::{Srt, Vtt}` select a 10-flag `Options` table (required `WEBVTT`
    signature, `NOTE`/`STYLE`/`REGION` blocks, optional hours, `,` vs `.`
    milliseconds, cue settings, inline markup, ordinal indices). 33 lex kinds;
    the semantic layer tells a cue's start timestamp from its end, a first text
    line from its continuations, and a timing-tag timestamp from a cue's own.
    Measured on the fixtures: 9 specific kinds for srt, 32 for vtt, 0
    diagnostics — so `vtt` is a cargo alias of `srt` and two ids cost one crate.
    15 recovery codes, five of them WebVTT-only.
  - `tokenizer-ics` (new crate, 3.7k lines) is an iCalendar engine: `BEGIN:` /
    `END:` component nesting, `NAME;PARAM=…:value` content lines with quoted
    parameter values, line folding, `\,` / `\;` / `\N` escapes, CRLF records,
    and typed values (`date`, `date-time`, `duration`, `period`, `recur`,
    `uri`, `text`). 15 lex kinds and 23 semantic kinds (20 outside the generic
    vocabulary) with 18 recovery codes, including `missing-vcalendar-wrapper`
    and per-component required-property checks. Measured on its fixture: 20
    format-specific kinds, 0 diagnostics.
- Playground palette now names a colour for every kind the batch-3 formats emit
  (+67 kinds, including the lex-only srt/vtt and ini vocabularies that only the
  syntax layer shows), gated by a new `catalog.test.js` check that tokenizes
  every picker sample on both layers and fails if any kind falls through to the
  hashed fallback colour. The only allowed fallbacks are url's `u-*` parts,
  which are matched by prefix rule on purpose. `catalog.test.js` also pins the
  measured specific-kind vocabulary of the five new formats, and
  `language-cases.js` adds 48 fixture cases across them (482 JS tests pass).
- `tests/wiring_completeness.rs`: the executable half of the structure review's
  §9.3 checklist. Thirteen checks make a half-wired engine fail the merge gate —
  the ten described in this bullet, plus `only_format_engines_advertise_validate`
  under *Changed* and the valid/broken pair in the next two bullets:
  every plugin crate reachable through a named feature, every `dep:` target
  present, every optional dependency gated, `formats`/`top20`/`wave7` equal to
  the core tables, `all-languages` transitively covering every preset, the
  generic-kind baseline shared with `playground/src/catalog.js`, the playground
  picker and fixture matrix equal to the registry, and every format engine
  parsing its own `tests/fixtures/formats/<id>.txt` with zero diagnostics while
  emitting at least one non-generic kind. Two more sweep those fixtures by
  truncation: `no_format_engine_panics_or_stalls_on_a_truncated_document` cuts
  each fixture at every character boundary and requires the token stream to tile
  that prefix exactly inside a warm-up-excluded time budget, so "recovers instead
  of hanging" is a measured claim rather than prose (measured: ICS is linear —
  695 KB in 80 ms — and a warm prefix costs 0.1 ms, while a cold first touch on
  a loaded machine measured 61 ms, so the budget is 1 s per prefix plus 30 s per
  format sweep rather than a tight per-call wall clock);
  `every_format_diagnostic_code_is_kebab_case` walks the same corpus and checks
  that every emitted code is kebab-case with a non-empty message and an
  in-bounds span, then asserts the sweep as a whole reaches 40 distinct codes so
  the recovery vocabulary cannot pass by silently reporting nothing.
- `tests/fixtures/languages/<id>.txt`: a valid document for each of the 49 wave
  languages, exported from the playground's own picker samples by the new
  `playground/scripts/export-language-fixtures.mjs` (`npm run
  export:language-fixtures`). Before this corpus existed the shared fullkit
  pipeline was untested in both directions on languages: the fixture matrix
  marks 73 `expectValid` and 30 `expectValid: false` cases, and all 103 of them
  are formats. `catalog.test.js` adds a matching gate that requires each file to
  still equal its picker sample byte-for-byte and runs all 69 samples through
  their engines at both layers, expecting no diagnostics on any of them (487 JS
  tests pass).
- Two gates over that corpus, one per direction.
  `every_engine_is_quiet_on_its_valid_fixture` runs all 69 registered engines on
  their valid document at both layers and requires zero diagnostics;
  `every_language_engine_flags_unbalanced_delimiters` covers the other half,
  asserting 11 broken shapes across go, python, lisp, scheme, sql, java,
  powershell, assembly and zig come back flagged with the expected code and an
  in-bounds span, and that 6 interpolation shapes (`${…}`, `#{…}`, `{$…}`,
  `$item->{…}` and a brace inside a template literal) stay quiet — an
  `unclosed-delimiter` that fired inside a string would be worse than none.
- `core::markup_full::MarkupFlavor`, so HTML is parsed as HTML. `parse_markup`
  keeps strict XML rules and `parse_markup_as(source, MarkupFlavor::Html5)` adds
  the four dialect rules the XML reading cannot express: 14 void elements end at
  their `>`, four raw-text elements (`script`, `style`, `textarea`, `title`) run
  to their own close tag whatever the body holds, 14 elements may omit their end
  tag (`<li>a<li>b`, `<td>`, `<p>`), and tag names fold ASCII case. `tokenizer-html`
  switches to the new flavor; `tokenizer-xml` keeps the strict one and now has
  matrix cases proving it rejects what HTML allows (`<br>`, `<A></a>`).
- `langkit::highlight_markup`'s `htmlish` parameter does something. It was
  accepted and discarded (`let _ = htmlish;`), so an HTML `<script>` body was
  lexed as markup at the first `<` inside it and the playground showed
  `< 2) console.log("ok");</script>` as one `tag` token — while the parser, and
  therefore the verdict, said the document was fine. Raw-text bodies are now one
  `text` token in both readers, from a shared `langkit::HTML_RAW_TEXT` +
  `langkit::find_close_tag`, and `lex_markup` takes the flavor so XML keeps
  reading the same bytes as markup. **Breaking for `tokenizer-core` direct
  users:** `lex_markup(source)` became `lex_markup(source, MarkupFlavor)`; no
  crate in the workspace called it.
- `stray-close-tag`: a close tag with no element open, reachable at document
  level where nothing else can report it.
- Six `expectValid` and four invalid html cases plus two xml cases in
  `playground/tests/language-cases.js`, seven `markup_full` unit tests pinning
  the dialect in the tree, the token stream and the gap between the two flavors. The playground's HTML sample and
  `tests/fixtures/formats/html.txt` are now a real document (head with void
  `meta`/`link`, a `<style>` rule block, omitted `</p>`/`</li>`, a `<script>`
  body containing `<`), so the format fixture gate and the per-prefix truncation
  sweep exercise those paths. JS matrix 499 tests.
- Full multi-language pipeline in `core::fullkit` (lex → recovering parse →
  shared AST → semantic tokens) for programming/data languages.
- Full markup AST pipeline in `core::markup_full` for HTML/XML.
- 56 language crates + feature groups `wave1`…`wave7`, `top20`, `next20`,
  `all-languages`.
- Rush scripting language engine (`tokenizer-rush`, feature `rush`, wave6).
- TIOBE-style top 20 as first-class `top20` feature (full engines).
- Next 20 popular languages as `next20` / `wave7`: groovy, haskell, elixir,
  erlang, clojure, fsharp, ocaml, lisp, scheme, solidity, zig, nim, dlang,
  cobol, ada, prolog, abap, vhdl, verilog, graphql.
- Docs: `docs/languages.md`.
- Docs: `docs/structure-review.md` — measured audit of the workspace against
  this project's own contract (SOLID, DRY, modularity, pluggability), with the
  phased cleanup plan it implies.
- Playground WASM case matrix covering every registered language id.
- Playground UI/UX for all language types: searchable grouped language
  combobox, shared `?lang=&mode=&layer=` state, per-language example case
  picker from the fixture matrix, token-kind legend with hover/pin
  filtering, inline colors for every engine kind (hashed fallback), line
  numbers, cursor `L:col` readout, and token-map render cap.

### Changed

- `VALIDATE` is now earned by a grammar instead of inherited from a shared
  descriptor. `fullkit::FULL_ENGINE_CAPS` drops it, so the 49 wave languages
  advertise `LEX|PARSE|SEMANTIC` and the badge belongs to exactly the 20
  format engines: measured on the playground's own valid samples, the shared
  recovering parser raised `unexpected-token` / `expected-token` on 25 of them
  (valid go `s := "hi"` among them) while reporting nothing at all for broken
  `function f( {` and `SELECT * FROM`. The capability partition is now
  49 `lex|parse|semantic`, 18 `lex|parse|semantic|validate`, `json`
  (`+cst|navigate|visitor`) and `url` (`lex|validate`).
  - `tokenizer-toml`, `tokenizer-yaml`, `tokenizer-html` and `tokenizer-xml`
    keep `VALIDATE` by declaring their own capability set rather than borrowing
    `full_descriptor` / `FULL_CAPS`: each rejects a real spec violation
    (`[s`, `a: [1,`, a mismatched or unclosed element) and stays silent on the
    valid document, which is what the badge claims.
  - Two gates pin it: `only_format_engines_advertise_validate` in
    `tests/wiring_completeness.rs` (check 11, registry vs `FORMAT_IDS`) and
    `only the format family advertises validation` plus
    `an engine that claims validation is quiet on valid input` in
    `playground/tests/catalog.test.js`, which replays all 73 `expectValid`
    cases of the badge-holding engines and fails if any comes back flagged.
  - The playground stops rendering a verdict it did not earn: the status pill
    reads `VALID` / `N DIAGS` only for a validating engine, and `TOKENIZED` /
    `N FLAGS · NOT VALIDATED` otherwise; the same split applies to the batch
    matrix row styling, the compare-view verdict and the diagnostics panel copy.
  - The new badge gate immediately found a wrong fixture rather than a wrong
    engine: `json/jsonc-comment` carried a trailing comma, which JSONC accepts,
    so it is now two cases — `jsonc-allows-trailing-comma` (valid) and
    `trailing-comma-rejected-in-strict` (invalid) — and the JS matrix is 486
    tests.
- `SEMANTIC` tokens must be earned: 30 engines returned a stream byte-identical
  to `syntax` on their entire test matrix, including html/xml where
  `semantic_tokens(source)` delegates to `self.lex(source)`. Measured against
  hand-written representative programs, only ~9 actually demonstrate semantic
  insight, while 23 stay identical (css, toml, yaml, html, xml, markdown).
  Dropping SEMANTIC from these engines follows the VALIDATE precedent: the badge
  means "this layer adds analysis" not "this layer exists". **Breaking for
  `tokenizer-core` direct users:** `htmlish` parameter in `langkit::highlight_markup`
  was a dead variable (`let _ = htmlish;`), so an HTML `<script>` body was lexed
  as markup at the first `<` inside it — the playground showed
  `< 2) console.log("ok");</script>` as one `tag` token. Now `htmlish` drives
  raw-text handling through a shared `HTML_RAW_TEXT` + `find_close_tag`, so
  script/style/body runs to their close tag without parsing `<` as markup; this
  matches the tokenizer-core fix above but is separate.
- `core::fullkit` is recovery-first: the parser recovers in silence, and only
  the token stream is allowed to report a problem. Dropping `VALIDATE` from the
  badge made the noise visible but did not remove it, so the two parser
  diagnostic sites are gone (`expect_text` no longer returns a diagnostic, and an
  unrecognized construct in `parse_prefix` bumps and yields `Expr::Error`),
  `Parser` lost its `diagnostics` field, and every diagnostic in the shared
  pipeline now comes from the lex + delimiter pass. Measured on the 69 valid
  documents: 76 diagnostics across 25 of them before, 0 after, with 11/11 broken
  shapes still flagged.
  - In their place, `check_delimiters` proves bracket balance from the token
    stream alone — language-independent, so it needs no per-profile grammar:
    `unclosed-delimiter` points at the opener that never closed, and a closer
    with no matching opener raises `stray-delimiter` and drops that opener, so
    one typo does not cascade into a diagnostic per remaining token. Delimiters
    inside literals are not counted, which is what makes the claim safe on
    `"total: $item->{n}"`. `FULL_ENGINE_CAPS` now documents what the pipeline can
    actually prove: `s := "hi"` is accepted and `func f( {` is rejected, but so
    is `SELECT * FROM`.

### Fixed

- `tokenizer-html` stops flagging valid HTML. It advertises `VALIDATE`, and under
  the XML rules of `parse_markup` that claim was false on the ordinary shapes: of
  20 hand-written documents, **12 came back with `mismatched-tag` /
  `unclosed-element`** — a `<meta>` in `<head>` produced three diagnostics,
  `<ul><li>a<li>b</ul>` produced three, `<script>if (a < b)` produced two, and
  `<DIV>x</div>` one — while a document the spec ends early,
  `<script>var s = "</script>";</script>`, was accepted. After
  `MarkupFlavor::Html5`: 0 of 19 valid shapes flagged (the `"</script>"` case
  moved to the invalid list, where it is now reported as `stray-close-tag`), with
  the broken direction intact — `<div>a`, `<div`, `<script>var a = 1;` and `</p>`
  still fail, and `<div>a</span></div>` now yields exactly one
  `mismatched-tag` because an unmatched end tag is ignored per spec instead of
  closing the element and turning the author's real `</div>` into a second
  mistake. XML gets stricter by the same change: `<a></b>` reports both the
  mismatch and the element that stayed open.
- `fullkit` no longer mis-lexes a template literal. The valid-document gate
  caught it from the other side: for javascript and typescript, backticks were
  punctuation, so a `const t = \`x${y}z\`;` sample highlighted as identifiers
  and — worse, once the delimiter pass existed — a brace inside an unfinished
  template string was reported as `unclosed-delimiter`. A backtick now opens one
  `StringLit` span (escapes honored, an unmatched one left as ordinary
  punctuation rather than swallowing the rest of the file) scoped to the five
  profiles where `$` names a variable: groovy, javascript, php, perl and
  typescript. Languages that also write backticks without that flag are
  untouched by design — haskell uses them for an infix call, sql for a quoted
  identifier, and bash command substitution stays punctuation, which is a
  highlighting gap the flag does not cover rather than a false error. All 49
  language fixtures contain zero backticks, so the change is corpus-neutral.
- `tokenizer-url` no longer emits a zero-length token for `http://host:`, where
  a `host:` announces a port slot and leaves it empty. `verify_lossless_spans`
  forbids empty spans workspace-wide, and the new truncation sweep reached the
  same input from the other side: it failed on url's fixture at 13 bytes. The
  empty slot is now carried as `UrlTokenization::empty_port`, an
  `Option<Span>` fact about the authority, while the colon stays the `u-sep`
  separator token it already was. The `url-empty-port` diagnostic fires from
  exactly that span, so hosts see the same error at the same offsets with a
  token stream that now tiles the source. `tokenizer.test.js`'s span check went
  from `end >= start` to `end > start` to match, and passes for all 69 engines on
  both layers; `language-cases.js` adds an `empty-port-flagged-not-typed` url
  case so the shape stays covered in the playground matrix (482 JS tests pass).

## [0.4.0] - 2026-08-08

### Added

- Workspace crate `themoretheless-tokenizer-core` with shared `Span`, source
  positions, diagnostics, language/dialect ids, capability flags, input limits,
  lossless helpers, object-safe `HostLanguage`, and a static language registry.
- Workspace crates `themoretheless-tokenizer-json` and
  `themoretheless-tokenizer-url` as the first language plugins.
- Facade helpers `register_builtins`, `builtin_registry`, and `analyze_host`.
- Multi-language playground bridge `tokenization(language, source, mode, layer)`
  plus WASM `tokenize`; JSON-only entry remains for compatibility.
- Convenience API `api::Source` / `Analysis` (`syntax`, `highlight`, `errors`)
  plus `api::quick` helpers and `api::prelude`.
- Concepts glossary: `docs/concepts-and-api.md`.
- Design contract for multi-language Cargo plugins in `docs/plugin-api-design.md`.

### Changed

- Facade re-exports core primitives and language crates behind features
  `json` (default) and `url` (default).
- Package layout is a multi-crate workspace; consumers can still depend on the
  facade crate alone.

## [0.3.1] - 2026-08-03

### Added

- JSON fixture conformance coverage, deterministic property and differential
  tests, and reproducible benchmarks.
- CI checks on stable Rust.
- Dual licensing under MIT or Apache-2.0.
- Crates.io publication checks and a checksum-verified release workflow.
- Offset-based AST navigation with stable paths through duplicate object keys.
- A deterministic, object-safe AST visitor with subtree skipping and early exit.
- A lossless, AST-backed concrete syntax tree plus validated batch text edits.
- A Vue and WebAssembly playground for visually inspecting JSON tokenization.
- GitHub Pages deployment through the shared organization workflow templates.

### Changed

- Package metadata and installation documentation now describe the complete
  JSON/JSONC syntax engine.

## [0.2.0] - 2026-08-01

### Added

- A strict, lossless JSON lexer with exact token spans and bounded diagnostics.
- A recovering parser with a borrowing, order-preserving AST, duplicate-key
  preservation, exact number spellings, and checked numeric conversions.
- JSONC options for comments, an initial BOM, and trailing commas.
- Parser-aware semantic tokens and UTF-8, Unicode-scalar, and UTF-16 source
  position conversion.
- Configurable input, token, nesting-depth, and diagnostic limits.

### Changed

- Expanded the crate from a highlighting tokenizer into a JSON/JSONC syntax
  engine while retaining `JsonTokenizer`, `Tokenizer`, and `tokenize_json` for
  compatibility.

## [0.1.0] - 2026-08-01

### Added

- Initial dependency-free JSON tokenizer with UTF-8 byte spans, diagnostics,
  semantic token categories, and the `JsonTokenizer` compatibility facade.

[Unreleased]: https://github.com/themoretheless/tokenizer/compare/v0.8.0...HEAD
[0.6.0]: https://github.com/themoretheless/tokenizer/compare/v0.4.0...v0.6.0
[0.7.0]: https://github.com/themoretheless/tokenizer/compare/v0.6.0...v0.7.0
[0.4.0]: https://github.com/themoretheless/tokenizer/compare/v0.3.1...v0.4.0
[0.3.1]: https://github.com/themoretheless/tokenizer/compare/v0.2.0...v0.3.1
[0.2.0]: https://github.com/themoretheless/tokenizer/compare/v0.1.0...v0.2.0
[0.1.0]: https://github.com/themoretheless/tokenizer/releases/tag/v0.1.0

[0.8.0]: https://github.com/themoretheless/tokenizer/compare/v0.7.0...v0.8.0
