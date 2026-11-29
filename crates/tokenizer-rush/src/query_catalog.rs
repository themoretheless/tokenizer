//! Named collection queries shared by the editor and both execution engines.
use crate::Builtin;
use std::{collections::HashMap, sync::LazyLock};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QueryAction {
    First,
    Last,
    Single,
    Count,
    Any,
    All,
    None,
    FirstIndex,
    LastIndex,
    Indices,
    Collect,
    Reject,
    TakeWhile,
    SkipWhile,
    TakeUntil,
    SkipUntil,
    Partition,
}

macro_rules! predicates {
    ($emit:ident, $($context:tt)*) => {
        $emit! { [$($context)*]
            (Lt, "Lt", 1),
            (Le, "Le", 1),
            (Gt, "Gt", 1),
            (Ge, "Ge", 1),
            (Between, "Between", 2),
            (Outside, "Outside", 2),
            (Positive, "Positive", 0),
            (Negative, "Negative", 0),
            (Zero, "Zero", 0),
            (Even, "Even", 0),
            (Odd, "Odd", 0),
            (Integral, "Integral", 0),
            (StartsWith, "StartsWith", 1),
            (EndsWith, "EndsWith", 1),
            (TextEq, "TextEq", 1),
            (EmptyText, "EmptyText", 0),
            (Number, "Number", 0),
            (Int, "Int", 0),
            (Float, "Float", 0),
            (Bool, "Bool", 0),
            (True, "True", 0),
            (False, "False", 0),
            (Null, "Null", 0),
            (String, "String", 0),
            (List, "List", 0),
            (Tuple, "Tuple", 0),
            (Record, "Record", 0),
            (Some, "Some", 0),
            (None, "None", 0),
            (Ok, "Ok", 0),
            (Err, "Err", 0),
            (HasKey, "HasKey", 1),
        }
    };
}

macro_rules! define_predicates {
    ([] $(($variant:ident, $suffix:literal, $args:literal),)*) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum QueryPredicate { $($variant),* }
        impl QueryPredicate {
            pub(crate) fn arguments(self) -> usize {
                match self { $(Self::$variant => $args),* }
            }
        }
    };
}
predicates!(define_predicates,);

macro_rules! action_entries {
    ([$action:ident, $prefix:literal] $(($variant:ident, $suffix:literal, $args:literal),)*) => {
        &[$((concat!($prefix, $suffix),
             Builtin::Query(QueryAction::$action, QueryPredicate::$variant))),*]
    };
}
pub(crate) const GROUPS: &[&[(&str, Builtin)]] = &[
    predicates!(action_entries, First, "first"),
    predicates!(action_entries, Last, "last"),
    predicates!(action_entries, Single, "single"),
    predicates!(action_entries, Count, "count"),
    predicates!(action_entries, Any, "any"),
    predicates!(action_entries, All, "all"),
    predicates!(action_entries, None, "none"),
    predicates!(action_entries, FirstIndex, "firstIndex"),
    predicates!(action_entries, LastIndex, "lastIndex"),
    predicates!(action_entries, Indices, "indices"),
    predicates!(action_entries, Collect, "collect"),
    predicates!(action_entries, Reject, "reject"),
    predicates!(action_entries, TakeWhile, "takeWhile"),
    predicates!(action_entries, SkipWhile, "skipWhile"),
    predicates!(action_entries, TakeUntil, "takeUntil"),
    predicates!(action_entries, SkipUntil, "skipUntil"),
    predicates!(action_entries, Partition, "partition"),
];

pub(crate) fn lookup(name: &str) -> Option<Builtin> {
    static INDEX: LazyLock<HashMap<&str, Builtin>> = LazyLock::new(|| {
        GROUPS
            .iter()
            .flat_map(|group| group.iter().copied())
            .collect()
    });
    INDEX.get(name).copied()
}
