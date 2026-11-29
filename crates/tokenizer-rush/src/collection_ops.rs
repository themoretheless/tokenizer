//! Standalone operations. The executable examples also drive the API inventory.
use crate::Builtin;

macro_rules! operations {
    ($($name:ident ($min:literal, $max:literal) : $example:literal => $expected:literal;)+) => {
        #[allow(non_camel_case_types)]
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum CollectionOp { $($name),+ }
        impl CollectionOp {
            pub(crate) fn arity(self) -> (usize, usize) {
                match self { $(Self::$name => ($min, $max)),+ }
            }
            pub fn example(self) -> (&'static str, &'static str) {
                match self { $(Self::$name => ($example,$expected)),+ }
            }
        }
        pub(crate) const BUILTINS: &[(&str,Builtin)] = &[$((stringify!($name),Builtin::Collection(CollectionOp::$name))),+];
        pub(crate) fn lookup(name:&str) -> Option<Builtin> {
            match name { $(stringify!($name)=>Some(Builtin::Collection(CollectionOp::$name))),+, _=>None }
        }
    }
}
operations! {
    toList(1,1): "toList(range_iter(0,3))" => "[0,1,2]";
    keys(1,1): "keys({b:2,a:1})" => "['a','b']";
    values(1,1): "values({b:2,a:1})" => "[1,2]";
    entries(1,1): "entries({b:2,a:1})" => "[('a',1),('b',2)]";
    fromEntries(1,1): "fromEntries([('x',1),('x',3)])" => "{x:3}";
    union(2,2): "[2,1,2] | union([2,3,3]) | toList" => "[2,1,3]";
    intersect(2,2): "[3,1,3,2] | intersect([2,3,4]) | toList" => "[3,2]";
    except(2,2): "[3,1,3,2] | except([2]) | toList" => "[3,1]";
    concat(2,2): "[2,1] | concat([1,3]) | toList" => "[2,1,1,3]";
    chunk(2,2): "[1,2,3,4,5] | chunk(2) | toList" => "[[1,2],[3,4],[5]]";
    window(2,3): "[1,2,3,4,5] | window(3,2) | toList" => "[[1,2,3],[3,4,5]]";
    mergeSorted(2,2): "mergeSorted([1,3],[2,3])" => "[1,2,3,3]";
    unfold(2,2): "unfold(0, x => if x < 3 {Some((x,x+1))} else {None()})" => "[0,1,2]";
    zipLongest(3,3): "zipLongest([1,2],[3],0)" => "[(1,3),(2,0)]";
    pairwise(1,1): "[1,2,3] | pairwise" => "[(1,2),(2,3)]";
}
