use crate::Builtin;
use std::{collections::HashMap, sync::LazyLock};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct RoutineId(pub(crate) usize);
pub(crate) struct Routine {
    pub name: &'static str,
    pub arity: usize,
    pub sequence: bool,
    #[cfg_attr(not(feature = "runtime"), allow(dead_code))]
    pub source: &'static str,
    #[cfg_attr(not(feature = "runtime"), allow(dead_code))]
    pub module: &'static str,
    pub example: (&'static str, &'static str),
}
include!(concat!(env!("OUT_DIR"), "/routines.rs"));

impl RoutineId {
    pub(crate) fn spec(self) -> &'static Routine {
        &ROUTINES[self.0]
    }
    pub fn example(self) -> (&'static str, &'static str) {
        self.spec().example
    }
    pub fn returns_sequence(self) -> bool {
        self.spec().sequence
    }
    pub fn name(self) -> &'static str {
        self.spec().name
    }
}
pub(crate) fn lookup(name: &str) -> Option<Builtin> {
    static INDEX: LazyLock<HashMap<&str, Builtin>> =
        LazyLock::new(|| ENTRIES.iter().copied().collect());
    INDEX.get(name).copied()
}
