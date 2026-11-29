//! Engine-agnostic object layer behind the `Value::Bytecode*` variants.
//!
//! The tree-walk runtime treats engine-produced closures, sequences and
//! iterators as opaque trait objects; every engine (currently the bytecode VM)
//! supplies its own implementation. This keeps the dependency direction
//! one-way: the bytecode engine builds on the runtime substrate, never the
//! reverse.
use super::{RuntimeError, Sequence, Value};
use crate::memory::Budget;
use std::any::Any;
use std::rc::Rc;
use themoretheless_tokenizer_core::Span;

/// A compiled closure carried by `Value::BytecodeFunction`.
pub trait NativeClosure: std::fmt::Debug {
    /// Source-level name, if the closure was compiled from a named function.
    fn fn_name(&self) -> Option<&str>;
    /// Number of positional arguments the closure expects.
    fn arity(&self) -> usize;
    /// Heap bytes charged to retained-usage accounting for this closure.
    fn heap_size(&self) -> usize;
    fn as_any(&self) -> &dyn Any;
    /// Recover the erased `Rc` for engines that need their concrete type back.
    fn rc_any(self: Rc<Self>) -> Rc<dyn Any>;
    /// Engine-defined identity: same compiled function and same captures.
    fn native_eq(&self, other: &dyn NativeClosure) -> bool;
    /// Run the closure with the caller's remaining step budget on a shared
    /// heap ledger; returns the result value and the remaining fuel.
    fn run_with_budget(
        &self,
        arguments: &[Value<'static>],
        fuel: usize,
        memory: Budget,
    ) -> std::result::Result<(Value<'static>, usize), RuntimeError>;
}

impl PartialEq for dyn NativeClosure {
    fn eq(&self, other: &Self) -> bool {
        self.native_eq(other)
    }
}

/// A deferred-transformation sequence carried by `Value::BytecodeSequence`.
pub trait NativeSequence: std::fmt::Debug {
    /// Number of recursively nested collection sources.
    fn source_depth(&self) -> usize {
        0
    }
    fn as_any(&self) -> &dyn Any;
    /// Engine-defined equality over source and transformation stages.
    fn native_eq(&self, other: &dyn NativeSequence) -> bool;
    /// Convert into a tree-walk sequence, charging allocations to `memory`.
    fn to_runtime_sequence<'s>(
        &self,
        memory: &Budget,
        module: Option<&'s str>,
        span: Span,
    ) -> std::result::Result<Sequence<'s>, RuntimeError>;
}

impl PartialEq for dyn NativeSequence {
    fn eq(&self, other: &Self) -> bool {
        self.native_eq(other)
    }
}

/// An active iteration cursor carried by `Value::BytecodeIterator`.
pub trait NativeIterator: std::fmt::Debug {
    fn as_any(&self) -> &dyn Any;
    fn as_any_mut(&mut self) -> &mut dyn Any;
    /// Engine-defined equality over the cursor state.
    fn native_eq(&self, other: &dyn NativeIterator) -> bool;
}

impl PartialEq for dyn NativeIterator {
    fn eq(&self, other: &Self) -> bool {
        self.native_eq(other)
    }
}
