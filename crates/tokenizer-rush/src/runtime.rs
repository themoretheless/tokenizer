//! Bounded expression evaluator. Closures capture immutable snapshots.
#[allow(unused_imports)]
use crate::{Block, Expr, ExprKind, Name, Stmt, StmtKind};
use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::rc::{Rc, Weak};
#[allow(unused_imports)]
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use themoretheless_tokenizer_core::Span;

pub(crate) mod builtins;
mod calls;
mod cell_gc;
mod coroutine;
mod env;
mod expr;
mod instance;
pub mod json;
pub(crate) use crate::memory;
mod model;
mod mutation;
#[cfg(feature = "vm")]
mod native;
pub(crate) use crate::ops;
pub(crate) mod linq;
mod queries;
mod routines;
pub(crate) use queries::{QueryInput, QueryLimits, run_query};
mod regions;
mod scheduler;
mod sequence;
mod stmt;
mod types;

pub use builtins::{Builtin, builtin_catalog};
pub use coroutine::{CoroutineId, CoroutineState};
pub use instance::{OwnedScriptInstance, ScriptState, StateValue};
pub use json::{parse as json_parse, stringify as json_stringify};
pub use model::{ModelInstance, ModelNode, ModelProgram};
#[cfg(feature = "vm")]
pub use native::{NativeClosure, NativeIterator, NativeSequence};
pub use regions::RegionStats;
pub use scheduler::{
    CoroutineScheduler, OwnedCoroutineScheduler, ScheduledState, ScheduledStep, WakeRequest,
};
pub use sequence::{HostSequence, HostSequenceIterator, Sequence};
pub use types::{
    CallFrame, CancellationToken, Closure, ExecutionLimits, HostCallback, HostFunction,
    HostRegistration, InlineVec, RecordMap, RecordShape, RuntimeError, SourceLocation, UserData,
    Value, ValueType,
};

type Result<T> = std::result::Result<T, RuntimeError>;

pub(crate) use env::{Binding, CaptureReference, CellId, Environment};
pub(crate) use ops::{exact_remainder, format_value_for_display};
use regions::RegionFrame;
#[allow(unused_imports)]
pub(crate) use sequence::{
    HostSource, SequenceCursor, SequenceSource, SequenceStage, SequenceStages, StageKind,
};
use stmt::Flow;
use types::{ContextualHostCallback, FunctionBody};
pub(crate) use types::{
    int_f64_cmp, int_f64_eq, is_int_literal, parse_f64_literal, parse_int_literal,
    parse_neg_int_literal, parse_signed_int_str,
};

/// One initialized script. Mutable captures and module caches survive calls.
/// Source and cancellation token must outlive the instance. Errors do not roll back mutations.
pub struct ScriptInstance<'a, 's> {
    pub(crate) runtime: Runtime<'a, 's>,
    pub(crate) environment: Environment<'s>,
    pub(crate) span: Span,
    pub(crate) initial_value: Value<'s>,
}
impl<'a, 's> ScriptInstance<'a, 's> {
    pub fn initial_value(&self) -> &Value<'s> {
        &self.initial_value
    }
    pub fn get(&self, name: &str) -> Option<Value<'s>> {
        match self.environment.get(name) {
            Some(Binding::Value(value)) => Some(value.clone()),
            Some(Binding::Cell(cell)) => Some(self.runtime.cells[cell.index].0.clone()),
            None => crate::catalog::lookup_builtin(name).map(Value::Builtin),
        }
    }
    /// Invoke a named callable with a fresh execution budget and the instance's token.
    pub fn call(
        &mut self,
        name: &str,
        arguments: &[Value<'s>],
        limits: ExecutionLimits,
    ) -> Result<Value<'s>> {
        self.runtime.reclaim_cells();
        if limits.max_depth > 64 {
            return self
                .runtime
                .error(self.span, "Maximum evaluation depth cannot exceed 64");
        }
        self.runtime.remaining = limits.steps;
        self.runtime.max_depth = limits.max_depth;
        self.runtime.max_collection_items = limits.max_collection_items;
        self.runtime.max_string_bytes = limits.max_string_bytes;
        self.runtime.use_vm = limits.use_vm;
        self.runtime
            .memory
            .set_limits(limits.max_heap_bytes, limits.max_allocated_bytes);
        self.runtime.check(self.span)?;
        let function = self.get(name).ok_or_else(|| RuntimeError {
            stack: Vec::new(),
            location: None,
            module: None,
            span: self.span,
            message: format!("Unknown function: {name}"),
        })?;
        for value in arguments {
            self.runtime.host_value_size(value, self.span, 0)?;
        }
        self.enforce_memory_limit()?;
        let value = self
            .runtime
            .call(function, Cow::Borrowed(arguments), self.span)?;
        self.enforce_memory_limit()?;
        Ok(value)
    }

    /// Invoke a named callable transactionally: if the call fails with a
    /// `RuntimeError` or evaluates to `None` / `Err`, all mutable cell bindings
    /// across the instance (including module state and captured closures) are
    /// rolled back to their pre-call values.
    pub fn call_transactional(
        &mut self,
        name: &str,
        arguments: &[Value<'s>],
        limits: ExecutionLimits,
    ) -> Result<Value<'s>> {
        self.runtime.reclaim_cells();
        self.runtime.begin_transaction(self.span)?;
        let result = self.call(name, arguments, limits);
        match &result {
            Ok(Value::Variant("None" | "Err", _)) | Err(_) => {
                self.runtime.rollback_transaction();
            }
            Ok(_) => {
                self.runtime.commit_transaction(self.span)?;
                self.runtime.reclaim_cells();
            }
        }
        result
    }

    /// Incrementally execute top-level statements in this instance's environment.
    /// Useful for REPL and interactive notebook sessions.
    pub fn eval_chunk(&mut self, source: &'s str) -> Result<Option<Value<'s>>> {
        let mut parsed = crate::parse(source);
        let (references, contracts) = crate::analysis::compile_analysis(&mut parsed);
        if !parsed.is_valid() {
            let diagnostic = parsed.diagnostics.first();
            return Err(RuntimeError {
                stack: Vec::new(),
                location: None,
                module: None,
                span: diagnostic.map_or(parsed.module.span, |d| d.span),
                message: diagnostic.map_or_else(
                    || "Invalid Rush program".into(),
                    |d| format!("{}: {}", d.code, d.message),
                ),
            }
            .locate(source));
        }
        if parsed.module.items.is_empty() {
            return Ok(None);
        }
        // Every chunk restarts spans at zero, so cached bodies from an earlier
        // chunk can belong to a different expression at the same offset.
        self.runtime.function_bodies.clear();
        let mut capture_refs: Vec<_> = references
            .into_iter()
            .map(|reference| CaptureReference {
                name: &source[reference.usage.start..reference.usage.end],
                usage: reference.usage,
                definition: reference.definition,
            })
            .collect();
        capture_refs.sort_by_key(|reference| reference.usage.start);
        self.runtime.current_references = Rc::new(capture_refs);
        if let Some(contracts_map) = self.runtime.contracts.get_mut(&None) {
            if let Some(cm) = Rc::get_mut(contracts_map) {
                cm.extend(contracts);
            } else {
                let mut new_contracts = (**contracts_map).clone();
                new_contracts.extend(contracts);
                *contracts_map = Rc::new(new_contracts);
            }
        }
        self.runtime.sources.insert(None, source);
        self.runtime.current_source = source;
        self.runtime.remaining = 1_000_000;
        self.runtime.check(parsed.module.span)?;

        let is_expr_or_show = matches!(
            parsed.module.items.last().map(|s| &s.kind),
            Some(StmtKind::Expr(_)) | Some(StmtKind::Show(_))
        );

        let (val, _) = self
            .runtime
            .statements(&parsed.module.items, &mut self.environment)
            .map_err(|e| e.locate(source))?;

        if is_expr_or_show {
            Ok(Some(val))
        } else {
            Ok(None)
        }
    }

    /// List active user-defined variables and their values.
    pub fn list_variables(&self) -> Vec<(&str, Value<'s>)> {
        let mut list = Vec::new();
        for (name, binding) in self.environment.bindings.iter() {
            if crate::catalog::lookup_builtin(name).is_some() {
                continue;
            }
            let val = match binding {
                Binding::Value(v) => v.clone(),
                Binding::Cell(cell) => {
                    if let Ok(idx) = self.runtime.cell_index(cell, Span::new(0, 0)) {
                        self.runtime.cells[idx].0.clone()
                    } else {
                        continue;
                    }
                }
            };
            list.push((*name, val));
        }
        list
    }
}

/// An analyzed program that can be evaluated repeatedly without reparsing.
pub struct Program<'s> {
    imports: Vec<Name<'s>>,
    pub(crate) contracts: Rc<HashMap<usize, crate::analysis::FunctionContract>>,
    pub(crate) parsed: crate::Parse<'s>,
    references: Rc<Vec<CaptureReference<'s>>>,
}
struct PreparedModules {
    interfaces: crate::analysis::ModuleInterfaces,
    root_contracts: Rc<HashMap<usize, crate::analysis::FunctionContract>>,
}
impl<'s> Program<'s> {
    /// Explicit public interface. None preserves the legacy returned-record interface.
    pub fn exports(&self) -> Option<Vec<Name<'s>>> {
        let mut found = false;
        let mut names = Vec::new();
        for statement in &self.parsed.module.items {
            if let StmtKind::Export(exports) = &statement.kind {
                found = true;
                names.extend(exports.iter().cloned());
            }
        }
        found.then_some(names)
    }
    /// All syntactic imports, including imports inside function and branch bodies.
    pub fn imports(&self) -> Vec<Name<'s>> {
        self.imports.clone()
    }
    pub(crate) fn import_refs(&self) -> &[Name<'s>] {
        &self.imports
    }
    fn collect_imports(statements: &[Stmt<'s>]) -> Vec<Name<'s>> {
        fn visit_expr<'a, 's>(expr: &'a Expr<'s>, pending: &mut Vec<&'a [Stmt<'s>]>) {
            match &expr.kind {
                ExprKind::Try(inner)
                | ExprKind::Await(inner)
                | ExprKind::Unary { value: inner, .. }
                | ExprKind::Member { object: inner, .. } => visit_expr(inner, pending),
                ExprKind::TryBlock(body) => pending.push(&body.stmts),
                ExprKind::Region { budget, body, .. } => {
                    if let Some(budget) = budget {
                        visit_expr(budget, pending);
                    }
                    pending.push(&body.stmts);
                }
                ExprKind::If {
                    condition: scrutinee,
                    then_value,
                    else_value,
                }
                | ExprKind::IfLet {
                    value: scrutinee,
                    then_value,
                    else_value,
                    ..
                } => {
                    visit_expr(scrutinee, pending);
                    visit_expr(then_value, pending);
                    visit_expr(else_value, pending);
                }
                ExprKind::Lambda { body, .. } => visit_expr(body, pending),
                ExprKind::Binary { left, right, .. }
                | ExprKind::Assign {
                    target: left,
                    value: right,
                    ..
                }
                | ExprKind::Index {
                    object: left,
                    index: right,
                } => {
                    visit_expr(left, pending);
                    visit_expr(right, pending);
                }
                ExprKind::Call { callee, arguments } => {
                    visit_expr(callee, pending);
                    for arg in arguments {
                        visit_expr(arg, pending);
                    }
                }
                ExprKind::List(items) | ExprKind::Tuple(items) => {
                    for item in items {
                        visit_expr(item, pending);
                    }
                }
                ExprKind::Map(entries) => {
                    for (k, v) in entries {
                        visit_expr(k, pending);
                        visit_expr(v, pending);
                    }
                }
                ExprKind::RecordUpdate { entries } => {
                    for entry in entries {
                        match entry {
                            crate::RecordUpdateEntry::Spread(expr) => visit_expr(expr, pending),
                            crate::RecordUpdateEntry::Field(k, v) => {
                                visit_expr(k, pending);
                                visit_expr(v, pending);
                            }
                        }
                    }
                }
                ExprKind::Pipeline { input, stages } => {
                    visit_expr(input, pending);
                    for stage in stages {
                        visit_expr(stage, pending);
                    }
                }
                ExprKind::Match { value, arms } => {
                    visit_expr(value, pending);
                    for arm in arms {
                        if let Some(guard) = &arm.guard {
                            visit_expr(guard, pending);
                        }
                        visit_expr(&arm.value, pending);
                    }
                }
                ExprKind::Interpolate(parts) => {
                    for part in parts {
                        if let crate::InterpolationPart::Expr(sub) = part {
                            visit_expr(sub, pending);
                        }
                    }
                }
                _ => {}
            }
        }

        let mut imports = Vec::new();
        let mut pending = vec![statements];
        while let Some(statements) = pending.pop() {
            for statement in statements {
                match &statement.kind {
                    StmtKind::Import(name) => imports.push(name.clone()),
                    StmtKind::Function { body, .. } => pending.push(&body.stmts),
                    StmtKind::For { iterable, body, .. } => {
                        visit_expr(iterable, &mut pending);
                        pending.push(&body.stmts);
                    }
                    StmtKind::While { condition, body } => {
                        visit_expr(condition, &mut pending);
                        pending.push(&body.stmts);
                    }
                    StmtKind::Region { budget, body, .. } => {
                        if let Some(budget) = budget {
                            visit_expr(budget, &mut pending);
                        }
                        pending.push(&body.stmts);
                    }
                    StmtKind::LetElse {
                        value, else_block, ..
                    } => {
                        visit_expr(value, &mut pending);
                        pending.push(&else_block.stmts);
                    }
                    StmtKind::If {
                        condition: scrutinee,
                        then_block,
                        else_block,
                    }
                    | StmtKind::IfLet {
                        value: scrutinee,
                        then_block,
                        else_block,
                        ..
                    } => {
                        visit_expr(scrutinee, &mut pending);
                        pending.push(&then_block.stmts);
                        if let Some(block) = else_block {
                            pending.push(&block.stmts);
                        }
                    }
                    StmtKind::Struct { fields, .. } => {
                        for field in fields {
                            if let Some(constraint) = &field.constraint {
                                visit_expr(constraint, &mut pending);
                            }
                        }
                    }
                    StmtKind::Declaration {
                        value, constraint, ..
                    } => {
                        visit_expr(value, &mut pending);
                        if let Some(constraint) = constraint {
                            visit_expr(constraint, &mut pending);
                        }
                    }
                    StmtKind::Destructure { value, .. }
                    | StmtKind::Show(value)
                    | StmtKind::Yield(value)
                    | StmtKind::Expr(value) => visit_expr(value, &mut pending),
                    StmtKind::Return(Some(value)) => visit_expr(value, &mut pending),
                    _ => {}
                }
            }
        }
        imports
    }
    /// Validate the reachable module graph without running any module code.
    pub fn validate_modules(&self, modules: &[(&str, &Program<'_>)]) -> Result<()> {
        self.prepare_modules(modules).map(|_| ())
    }
    fn prepare_modules(&self, modules: &[(&str, &Program<'_>)]) -> Result<PreparedModules> {
        if modules.is_empty() && self.imports.is_empty() {
            return Ok(PreparedModules {
                interfaces: HashMap::new(),
                root_contracts: self.contracts.clone(),
            });
        }
        let mut registry = HashMap::new();
        for (name, program) in modules {
            if registry.insert(*name, *program).is_some() {
                return Err(RuntimeError {
                    stack: Vec::new(),
                    location: None,
                    module: None,
                    span: self.parsed.module.span,
                    message: format!("Duplicate module: {name}"),
                });
            }
        }
        let mut done = std::collections::HashSet::new();
        let mut active = std::collections::HashSet::new();
        let mut pending: Vec<(Option<&str>, &[Name<'_>], usize)> =
            vec![(None, self.import_refs(), 0)];
        while let Some((module, imports, index)) = pending.last_mut() {
            if *index == imports.len() {
                if let Some(name) = module {
                    active.remove(name);
                    done.insert(*name);
                }
                pending.pop();
                continue;
            }
            let import = &imports[*index];
            *index += 1;
            let Some(program) = registry.get(import.text) else {
                return Err(RuntimeError {
                    stack: Vec::new(),
                    location: None,
                    module: module.map(str::to_owned),
                    span: import.span,
                    message: format!("Unknown module: {}", import.text),
                });
            };
            if active.contains(import.text) {
                return Err(RuntimeError {
                    stack: Vec::new(),
                    location: None,
                    module: module.map(str::to_owned),
                    span: import.span,
                    message: format!("Cyclic module import: {}", import.text),
                });
            }
            if done.contains(import.text) {
                continue;
            }
            active.insert(import.text);
            let name = import.text;
            pending.push((Some(name), program.import_refs(), 0));
        }
        let reachable: Vec<_> = modules
            .iter()
            .copied()
            .filter(|(name, _)| done.contains(name))
            .collect();
        let interfaces = crate::analysis::module_interfaces(&reachable);
        let root = if self.imports.is_empty() {
            None
        } else {
            Some(crate::analysis::resolved_interface(
                &mut self.parsed.clone(),
                interfaces.clone(),
                None,
            ))
        };
        for (name, source, diagnostics) in std::iter::once((
            None,
            self.parsed.source,
            root.as_ref()
                .map(|i| i.diagnostics.as_slice())
                .unwrap_or(&[]),
        ))
        .chain(reachable.iter().map(|(name, program)| {
            (
                Some(*name),
                program.parsed.source,
                interfaces[*name].diagnostics.as_slice(),
            )
        })) {
            if let Some(d) = diagnostics.first() {
                return Err(RuntimeError {
                    stack: Vec::new(),
                    location: None,
                    module: name.map(str::to_owned),
                    span: d.span,
                    message: format!("{}: {}", d.code, d.message),
                }
                .locate(source));
            }
        }
        Ok(PreparedModules {
            root_contracts: root.map_or_else(|| self.contracts.clone(), |i| Rc::new(i.contracts())),
            interfaces,
        })
    }

    /// Require complete named-function contracts with the registered module interfaces available.
    pub fn validate_strict_modules(&self, modules: &[(&str, &Program<'_>)]) -> Result<()> {
        self.validate_modules(modules)?;
        let interfaces = crate::analysis::module_interfaces(modules);
        for (name, program) in
            std::iter::once((None, self)).chain(modules.iter().map(|(n, p)| (Some(*n), *p)))
        {
            let mut parsed = program.parsed.clone();
            crate::analysis::check_strict_modules(&mut parsed, interfaces.clone(), name);
            if let Some(d) = parsed.diagnostics.first() {
                return Err(RuntimeError {
                    stack: Vec::new(),
                    location: None,
                    module: name.map(str::to_owned),
                    span: d.span,
                    message: format!("{}: {}", d.code, d.message),
                }
                .locate(parsed.source));
            }
        }
        Ok(())
    }
    /// Compile with complete contracts for every named function. Ambiguous dynamic boundaries require annotations.
    pub fn compile_strict(source: &'s str) -> Result<Self> {
        let program = Self::compile(source)?;
        let mut parsed = program.parsed.clone();
        crate::analysis::check_strict(&mut parsed);
        if let Some(d) = parsed.diagnostics.first() {
            return Err(RuntimeError {
                stack: Vec::new(),
                location: None,
                module: None,
                span: d.span,
                message: format!("{}: {}", d.code, d.message),
            }
            .locate(source));
        }
        Ok(program)
    }
    pub(crate) fn parsed_clone(&self) -> crate::Parse<'s> {
        self.parsed.clone()
    }
    pub fn compile(source: &'s str) -> Result<Self> {
        Self::compile_parsed(crate::parse(source))
    }

    /// Compile a previously parsed or analyzed source, including runtime type checks.
    pub fn compile_parsed(mut parsed: crate::Parse<'s>) -> Result<Self> {
        let source = parsed.source;
        let (references, contracts) = crate::analysis::compile_analysis(&mut parsed);
        if !parsed.is_valid() {
            let diagnostic = parsed.diagnostics.first();
            return Err(RuntimeError {
                stack: Vec::new(),
                location: None,
                module: None,
                span: diagnostic.map_or(parsed.module.span, |d| d.span),
                message: diagnostic.map_or_else(
                    || "Invalid Rush program".into(),
                    |d| format!("{}: {}", d.code, d.message),
                ),
            }
            .locate(source));
        }
        let mut references: Vec<_> = references
            .into_iter()
            .map(|reference| CaptureReference {
                name: &source[reference.usage.start..reference.usage.end],
                usage: reference.usage,
                definition: reference.definition,
            })
            .collect();
        references.sort_by_key(|reference| reference.usage.start);
        Ok(Self {
            imports: Self::collect_imports(&parsed.module.items),
            parsed,
            references: Rc::new(references),
            contracts: Rc::new(contracts),
        })
    }
    /// Numeric inputs permit parameter/time updates without changing the source.
    pub fn run(
        &self,
        budget: usize,
        cancellation: &CancellationToken,
        inputs: &[(&'s str, f64)],
    ) -> Result<Value<'s>> {
        self.run_with_host(budget, cancellation, inputs, &[])
    }
    /// Execute a standalone program using the Bytecode VM when eligible and `limits.use_vm`
    /// is enabled, falling back transparently to the AST tree-walk interpreter otherwise.
    pub fn run_auto(
        &self,
        limits: ExecutionLimits,
        cancellation: &CancellationToken,
    ) -> Result<Value<'s>> {
        if limits.max_depth > 64 {
            return Err(RuntimeError {
                stack: Vec::new(),
                location: None,
                module: None,
                span: self.parsed.module.span,
                message: "Maximum evaluation depth cannot exceed 64".into(),
            });
        }
        #[cfg(feature = "vm")]
        if limits.use_vm
            && limits.max_collection_items == usize::MAX
            && limits.max_string_bytes == usize::MAX
            && let Some(bytecode) = self.scalar_bytecode()
        {
            return bytecode
                .execute_with_limits(limits, Some(cancellation))
                .map_err(|e| e.locate(self.parsed.source));
        }
        self.run_with_limits(limits, cancellation, &[], &[], &[])
    }
    /// Register host functions using the same callable values as Rush functions.
    pub fn run_with_host(
        &self,
        budget: usize,
        cancellation: &CancellationToken,
        inputs: &[(&'s str, f64)],
        functions: &[Rc<HostFunction>],
    ) -> Result<Value<'s>> {
        self.run_with_modules(budget, cancellation, inputs, functions, &[])
    }
    /// Modules are supplied explicitly; each module's final value must be a record.
    pub fn run_with_modules(
        &self,
        budget: usize,
        cancellation: &CancellationToken,
        inputs: &[(&'s str, f64)],
        functions: &[Rc<HostFunction>],
        modules: &[(&'s str, &Program<'s>)],
    ) -> Result<Value<'s>> {
        self.run_with_limits(
            ExecutionLimits::new(budget),
            cancellation,
            inputs,
            functions,
            modules,
        )
    }
    /// Execute with explicit step, evaluation-depth and data-size limits, shared by all modules
    /// and Rush function calls. Existing run methods use a depth ceiling of 64.
    pub fn run_with_limits(
        &self,
        limits: ExecutionLimits,
        cancellation: &CancellationToken,
        inputs: &[(&'s str, f64)],
        functions: &[Rc<HostFunction>],
        modules: &[(&'s str, &Program<'s>)],
    ) -> Result<Value<'s>> {
        if inputs.iter().any(|(_, value)| !value.is_finite()) {
            return Err(RuntimeError {
                stack: Vec::new(),
                location: None,
                module: None,
                span: self.parsed.module.span,
                message: "Invalid or duplicate input parameter".into(),
            });
        }
        let values: Vec<_> = inputs
            .iter()
            .map(|(name, value)| (*name, Value::Number(*value)))
            .collect();
        self.run_with_values(limits, cancellation, &values, functions, modules)
    }
    /// Execute once with arbitrary values, including host objects and event records.
    pub fn run_with_values(
        &self,
        limits: ExecutionLimits,
        cancellation: &CancellationToken,
        inputs: &[(&'s str, Value<'s>)],
        functions: &[Rc<HostFunction>],
        modules: &[(&'s str, &Program<'s>)],
    ) -> Result<Value<'s>> {
        Ok(self
            .instantiate(limits, cancellation, inputs, functions, &[], modules)?
            .initial_value)
    }
    /// Initialize top-level code once. Context registrations share the ordinary host signatures.
    pub fn instantiate<'a>(
        &self,
        limits: ExecutionLimits,
        cancellation: &'a CancellationToken,
        inputs: &[(&'s str, Value<'s>)],
        functions: &[Rc<HostFunction>],
        contextual: &[HostRegistration],
        modules: &[(&'s str, &Program<'s>)],
    ) -> Result<ScriptInstance<'a, 's>> {
        let prepared = self.prepare_modules(modules)?;
        if !functions.is_empty() || !contextual.is_empty() {
            let hosts: HashMap<_, _> = functions
                .iter()
                .map(|function| (function, true))
                .chain(
                    contextual
                        .iter()
                        .map(|registration| (&registration.function, registration.transactional)),
                )
                .map(|(function, transactional)| {
                    (
                        function.name.to_owned(),
                        Rc::new(crate::analysis::HostSignature {
                            parameters: function.parameters.clone(),
                            result: function.result.clone(),
                            transactional,
                        }),
                    )
                })
                .collect();
            for (name, program) in std::iter::once((None, self)).chain(
                modules
                    .iter()
                    .map(|(name, program)| (Some(*name), *program)),
            ) {
                let mut parsed = program.parsed.clone();
                crate::analysis::check_host_calls(
                    &mut parsed,
                    crate::InputLimits::conservative().max_diagnostics,
                    true,
                    hosts.clone(),
                );
                // Errors are fatal; non-fatal lints (e.g. region-escape
                // warnings) must not block a valid program.
                if !parsed.is_valid() {
                    let diagnostic = parsed.diagnostics.first();
                    return Err(RuntimeError {
                        module: name.map(str::to_owned),
                        span: diagnostic.map_or(parsed.module.span, |d| d.span),
                        message: diagnostic.map_or_else(
                            || "Invalid Rush program".into(),
                            |d| format!("{}: {}", d.code, d.message),
                        ),
                        stack: Vec::new(),
                        location: None,
                    }
                    .locate(parsed.source));
                }
            }
        }
        if limits.max_depth > 64 {
            return Err(RuntimeError {
                stack: Vec::new(),
                location: None,
                module: None,
                span: self.parsed.module.span,
                message: "Maximum evaluation depth cannot exceed 64".into(),
            });
        }
        let root_contracts = prepared.root_contracts;
        let memory =
            memory::Budget::with_allocated_limit(limits.max_heap_bytes, limits.max_allocated_bytes);
        let mut runtime = Runtime {
            module: None,
            early_return: None,
            coroutines: HashMap::new(),
            user_types: HashMap::new(),
            struct_fields: HashMap::new(),
            struct_constraints: HashMap::new(),
            host_inputs: std::collections::HashSet::new(),
            modules: HashMap::new(),
            module_cache: memory::Slots::new(&memory, 0)
                .expect("empty module cache requires no allocation"),
            loading: memory::Slots::new(&memory, 0)
                .expect("empty module stack requires no allocation"),
            module_globals: Environment::new(&memory),
            memory: memory.clone(),
            contracts: HashMap::from([(None, root_contracts)]),
            references: HashMap::from([(None, self.references.clone())]),
            current_references: self.references.clone(),
            cells: memory::Slots::new(&memory, 0)
                .expect("empty cell storage requires no allocation"),
            released_cells: Rc::new(RefCell::new(
                memory::Slots::new(&memory, 0).expect("empty release queue requires no allocation"),
            )),
            free_cells: memory::Slots::new(&memory, 0)
                .expect("empty free cell storage requires no allocation"),
            cell_ids: memory::Slots::new(&memory, 0)
                .expect("empty cell ID storage requires no allocation"),
            cell_allocations: 0,
            cell_collection_interval: 64,
            remaining: limits.steps,
            max_depth: limits.max_depth,
            max_collection_items: limits.max_collection_items,
            max_string_bytes: limits.max_string_bytes,
            use_vm: limits.use_vm,
            depth: 0,
            sources: HashMap::from([(None, self.parsed.source)]),
            current_source: self.parsed.source,
            memory_limit: usize::MAX,
            initial_data_bytes: 0,
            instance_roots: None,
            environment_pool: Vec::new(),
            function_bodies: HashMap::new(),
            region_stack: Vec::new(),
            cell_regions: Vec::new(),
            next_region: 0,
            skip_call_region: false,
            persistent_regions: Vec::new(),
            region_stats: Vec::new(),
            cancellation,
            contextual: contextual
                .iter()
                .map(|entry| {
                    (
                        Rc::as_ptr(&entry.function),
                        (entry.callback.clone(), entry.transactional),
                    )
                })
                .collect(),
            tx_stack: Vec::new(),
        };
        runtime.check(self.parsed.module.span)?;
        let mut environment = Environment::new(&memory);
        for &(name, builtin) in crate::catalog::core_builtins() {
            environment
                .insert(name, Value::Builtin(builtin))
                .map_err(|e| runtime.environment_error(self.parsed.module.span, e))?;
        }
        for function in functions
            .iter()
            .chain(contextual.iter().map(|entry| &entry.function))
        {
            if environment.contains_key(function.name)
                || crate::catalog::lookup_builtin(function.name).is_some()
            {
                return runtime.error(self.parsed.module.span, "Duplicate host function name");
            }
            environment
                .insert(function.name, Value::Host(function.clone()))
                .map_err(|e| runtime.environment_error(self.parsed.module.span, e))?;
        }
        for (name, value) in inputs {
            runtime.host_value_size(value, self.parsed.module.span, 0)?;
            if environment.contains_key(name) || crate::catalog::lookup_builtin(name).is_some() {
                return runtime.error(
                    self.parsed.module.span,
                    "Invalid or duplicate input parameter",
                );
            }
            environment
                .insert(name, value.clone())
                .map_err(|e| runtime.environment_error(self.parsed.module.span, e))?;
            runtime.host_inputs.insert((*name).to_owned());
        }
        runtime.module_globals = environment
            .try_clone()
            .map_err(|e| runtime.environment_error(self.parsed.module.span, e))?;
        for (name, program) in modules {
            runtime.sources.insert(Some(*name), program.parsed.source);
            if runtime
                .modules
                .insert(*name, program.parsed.module.clone())
                .is_some()
            {
                return runtime.error(self.parsed.module.span, "Duplicate module registration");
            }
            runtime.contracts.insert(
                Some(*name),
                prepared
                    .interfaces
                    .get(*name)
                    .map_or_else(|| program.contracts.clone(), |i| Rc::new(i.contracts())),
            );
            runtime
                .references
                .insert(Some(*name), program.references.clone());
        }
        let (initial_value, _) =
            runtime.module_statements(&self.parsed.module.items, &mut environment)?;
        runtime.instance_roots = Some(
            environment
                .try_clone()
                .map_err(|e| runtime.environment_error(self.parsed.module.span, e))?,
        );
        let mut instance = ScriptInstance {
            runtime,
            environment,
            span: self.parsed.module.span,
            initial_value,
        };
        instance.initialize_usage();
        Ok(instance)
    }
}

/// Evaluate a module's final expression with a shared expression/call budget.
pub fn evaluate(source: &str, budget: usize) -> Result<Value<'_>> {
    Program::compile(source)?.run(budget, &CancellationToken::default(), &[])
}

type CellUndoEntry<'s> = (usize, (Value<'s>, Option<ValueType>), Rc<CellId>);

/// Lazy write-barrier undo frame for nested transactional blocks and calls.
struct TransactionFrame<'s> {
    undo: memory::Slots<CellUndoEntry<'s>>,
    seen: std::collections::HashSet<usize>,
    spawned_coroutines: Vec<CoroutineId>,
    cached_modules: Vec<&'s str>,
}

/// Compiled runtime contract for `where` refinements on struct fields.
struct StructConstraint<'s> {
    module: Option<&'s str>,
    source: &'s str,
    environment: memory::Shared<Environment<'s>>,
    field_names: Vec<&'s str>,
    checks: Vec<(String, Expr<'s>)>,
}

pub(crate) struct Runtime<'a, 's> {
    pub(crate) module: Option<&'s str>,
    early_return: Option<Value<'s>>,
    coroutines: HashMap<CoroutineId, coroutine::Coroutine<'s>>,
    user_types: HashMap<(Option<&'s str>, &'s str), String>,
    struct_fields: HashMap<String, BTreeMap<String, ValueType>>,
    struct_constraints: HashMap<String, Rc<StructConstraint<'s>>>,
    host_inputs: std::collections::HashSet<String>,
    modules: HashMap<&'s str, crate::Module<'s>>,
    pub(crate) module_cache: memory::Slots<(&'s str, Value<'s>)>,
    pub(crate) loading: memory::Slots<&'s str>,
    module_globals: Environment<'s>,
    pub(crate) memory: memory::Budget,
    references: HashMap<Option<&'s str>, Rc<Vec<CaptureReference<'s>>>>,
    contracts: HashMap<Option<&'s str>, Rc<HashMap<usize, crate::analysis::FunctionContract>>>,
    pub(crate) current_references: Rc<Vec<CaptureReference<'s>>>,
    pub(crate) cells: memory::Slots<(Value<'s>, Option<ValueType>)>,
    released_cells: Rc<RefCell<memory::Slots<usize>>>,
    pub(crate) free_cells: memory::Slots<usize>,
    pub(crate) cell_ids: memory::Slots<Weak<CellId>>,
    cell_allocations: usize,
    cell_collection_interval: usize,
    remaining: usize,
    pub(crate) depth: usize,
    max_depth: usize,
    max_collection_items: usize,
    max_string_bytes: usize,
    #[cfg_attr(not(feature = "vm"), allow(dead_code))]
    use_vm: bool,
    sources: HashMap<Option<&'s str>, &'s str>,
    current_source: &'s str,
    memory_limit: usize,
    initial_data_bytes: usize,
    instance_roots: Option<Environment<'s>>,
    environment_pool: Vec<Environment<'s>>,
    /// Shared function bodies keyed by module, source identity and expression start.
    function_bodies: HashMap<(Option<&'s str>, usize, usize), Rc<FunctionBody<'s>>>,
    /// Active region (arena) frames, innermost last. Region id 0 is the
    /// global arena and has no frame.
    region_stack: Vec<RegionFrame>,
    /// Region id per cell slot, parallel to `cells`.
    cell_regions: Vec<u32>,
    next_region: u32,
    /// One-shot: the next `call_user` runs without an implicit call region
    /// because `arena_run` already supplied the region for it.
    skip_call_region: bool,
    /// Persistent arenas parked between `arena_run` calls: surviving cells
    /// keep the arena's stamp instead of promoting out, so the frame (and its
    /// budget accounting) lives until `arena_reset` or program end.
    persistent_regions: Vec<(String, RegionFrame)>,
    /// Aggregated per-name metrics; frames reference entries by index.
    /// Lookups are linear — the number of distinct region names is tiny.
    region_stats: Vec<RegionStats>,
    cancellation: &'a CancellationToken,
    contextual: HashMap<*const HostFunction, (ContextualHostCallback, bool)>,
    /// Active nested transactions (`try { ... }`, `call_transactional`, `ModelInstance::set`).
    tx_stack: Vec<TransactionFrame<'s>>,
}

impl<'s> Runtime<'_, 's> {
    fn host_value_size(&mut self, value: &Value<'s>, span: Span, depth: usize) -> Result<()> {
        self.value_size_limited(value, span, depth, crate::MAX_HOST_VALUE_DEPTH)
    }

    fn value_size_limited(
        &mut self,
        value: &Value<'s>,
        span: Span,
        depth: usize,
        max_depth: usize,
    ) -> Result<()> {
        if self.max_collection_items == usize::MAX
            && self.max_string_bytes == usize::MAX
            && self.memory.allocated_limit() == usize::MAX
        {
            return Ok(());
        }
        self.charge(1, span)?;
        if depth > max_depth {
            return self.error(span, "Host value nesting limit exceeded");
        }
        match value {
            Value::String(text) => self.string_growth(0, text.len(), span)?,
            Value::List(items) | Value::Tuple(items) => {
                self.collection_growth(0, items.len(), span)?;
                for item in items {
                    self.value_size_limited(item, span, depth + 1, max_depth)?;
                }
            }
            // Option/Result payloads have fixed arity, not collection length.
            // Their nested data still needs validation.
            Value::UserData(data) => {
                for item in &data.values {
                    self.value_size_limited(item, span, depth + 1, max_depth)?;
                }
            }
            Value::Variant(_, items) => {
                for item in items {
                    self.value_size_limited(item, span, depth + 1, max_depth)?;
                }
            }
            Value::Record(fields) => {
                self.collection_growth(0, fields.len(), span)?;
                for (key, value) in fields {
                    self.string_growth(0, key.len(), span)?;
                    self.value_size_limited(value, span, depth + 1, max_depth)?;
                }
            }
            Value::Polygon(polygon) => self.collection_growth(0, polygon.points().len(), span)?,
            Value::Mesh(mesh) => {
                self.collection_growth(0, mesh.vertices().len(), span)?;
                self.collection_growth(0, mesh.triangles().len(), span)?;
            }
            _ => {}
        }
        Ok(())
    }
    fn string_growth(&self, current: usize, added: usize, span: Span) -> Result<()> {
        let Some(size) = current.checked_add(added) else {
            return self.error(span, "String byte limit exceeded");
        };
        if size > self.max_string_bytes {
            return self.error(span, "String byte limit exceeded");
        }
        // String results are built into a fresh buffer, so the cumulative work
        // budget is charged the full result size, not just the marginal bytes.
        if self.memory.charge_allocated(size).is_err() {
            return self.error(span, "Allocation limit exceeded");
        }
        Ok(())
    }
    fn collection_growth(&self, current: usize, added: usize, span: Span) -> Result<()> {
        let Some(size) = current.checked_add(added) else {
            return self.error(span, "Collection item limit exceeded");
        };
        if size > self.max_collection_items {
            return self.error(span, "Collection item limit exceeded");
        }
        // Collections grow amortized: charge the marginal items at the size of
        // one Value slot. Real capacity reservations are covered separately by
        // memory::Cover at eager-operation buffers.
        let bytes = added.saturating_mul(std::mem::size_of::<Value>());
        if self.memory.charge_allocated(bytes).is_err() {
            return self.error(span, "Allocation limit exceeded");
        }
        Ok(())
    }
    fn check(&self, span: Span) -> Result<()> {
        if self.cancellation.is_cancelled() {
            self.error(span, "Execution cancelled")
        } else {
            Ok(())
        }
    }
    fn charge(&mut self, amount: usize, span: Span) -> Result<()> {
        self.check(span)?;
        self.remaining = self
            .remaining
            .checked_sub(amount)
            .ok_or_else(|| RuntimeError {
                stack: Vec::new(),
                location: None,
                module: self.module.map(str::to_owned),
                span,
                message: "Execution limit exceeded".into(),
            })?;
        Ok(())
    }
    fn error<T>(&self, span: Span, message: &str) -> Result<T> {
        Err(RuntimeError {
            stack: Vec::new(),
            location: None,
            module: self.module.map(str::to_owned),
            span,
            message: message.into(),
        })
    }
    #[inline]
    pub(super) fn in_transaction(&self) -> bool {
        !self.tx_stack.is_empty()
    }
    /// Open a nested transaction frame with `O(1)` zero-allocation setup.
    /// Cell values are recorded lazily on first mutation (`reserve_cell_undo` / `commit_cell_undo`).
    pub(super) fn begin_transaction(&mut self, span: Span) -> Result<()> {
        let undo =
            memory::Slots::new(&self.memory, 0).map_err(|e| self.environment_error(span, e))?;
        self.tx_stack.push(TransactionFrame {
            undo,
            seen: std::collections::HashSet::new(),
            spawned_coroutines: Vec::new(),
            cached_modules: Vec::new(),
        });
        Ok(())
    }
    /// Reserve a slot in the innermost transaction's undo log prior to mutating `cells[index]`.
    pub(super) fn reserve_cell_undo(&mut self, index: usize, span: Span) -> Result<bool> {
        let Some(frame) = self.tx_stack.last_mut() else {
            return Ok(false);
        };
        if frame.seen.contains(&index) {
            return Ok(false);
        }
        if self.cell_ids.get(index).and_then(Weak::upgrade).is_none() {
            return Ok(false);
        }
        if let Err(e) = frame.undo.reserve(1) {
            return Err(self.environment_error(span, e));
        }
        Ok(true)
    }
    /// Record the pre-mutation value of `cells[index]` into the innermost undo log.
    pub(super) fn commit_cell_undo(&mut self, index: usize, previous: Value<'s>) {
        if let Some(frame) = self.tx_stack.last_mut()
            && !frame.seen.contains(&index)
            && let Some(id) = self.cell_ids.get(index).and_then(Weak::upgrade)
        {
            let contract = self.cells[index].1.clone();
            frame
                .undo
                .push((index, (previous, contract), id))
                .expect("undo slot reserved before cell mutation");
            frame.seen.insert(index);
        }
    }
    /// Commit the innermost transaction, merging its undo log into any enclosing
    /// parent transaction so an outer abort still restores pre-outer state.
    pub(super) fn commit_transaction(&mut self, span: Span) -> Result<()> {
        let Some(mut child) = self.tx_stack.pop() else {
            return Ok(());
        };
        if let Some(parent) = self.tx_stack.last_mut() {
            while let Some((index, previous, id)) = child.undo.pop() {
                if parent.seen.insert(index)
                    && let Err(e) = parent.undo.push((index, previous, id))
                {
                    return Err(self.environment_error(span, e));
                }
            }
            parent.spawned_coroutines.extend(child.spawned_coroutines);
            parent.cached_modules.extend(child.cached_modules);
        }
        Ok(())
    }
    /// Roll back the innermost transaction: restore dirty cells, discard tasks
    /// and module cache entries created inside it, and reclaim temporary cells.
    pub(super) fn rollback_transaction(&mut self) {
        let Some(frame) = self.tx_stack.pop() else {
            return;
        };
        for (index, value, _) in frame.undo.iter() {
            self.cells[*index] = value.clone();
        }
        for id in &frame.spawned_coroutines {
            self.coroutines.remove(id);
        }
        for module_name in &frame.cached_modules {
            if let Ok(idx) = self
                .module_cache
                .binary_search_by_key(module_name, |(key, _)| *key)
            {
                let len = self.module_cache.len();
                self.module_cache[idx..len].rotate_left(1);
                let _ = self.module_cache.pop();
            }
        }
        drop(frame);
        self.reclaim_cells();
    }
}
