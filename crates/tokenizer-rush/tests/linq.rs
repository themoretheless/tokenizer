#![cfg(feature = "runtime")]
use themoretheless_tokenizer_rush::{Value, evaluate};

fn check(source: &str) {
    assert_eq!(
        evaluate(source, 5000).unwrap(),
        Value::Bool(true),
        "{source}"
    );
    #[cfg(feature = "vm")]
    assert_eq!(
        themoretheless_tokenizer_rush::evaluate_bytecode(source, 5000).unwrap(),
        Value::Bool(true),
        "{source}"
    );
}

#[test]
fn keyed_order_distinct_and_join_preserve_source_order() {
    for script in [
        "let xs=[{k:2,id:'a'},{k:1,id:'b'},{k:2,id:'c'}]\n(xs | orderBy(x => x.k) | map(x => x.id) | toList) == ['b','a','c']",
        "(iter(['ab','aa','zz']) | orderByDescending(x => len(x)) | toList) == ['ab','aa','zz']",
        "(range(0,4) | orderByDescending(x => x) | toList) == [3,2,1,0]",
        "mut calls=0\nfn key(x) { calls+=1; return x }\nlet ys=orderBy([3,1,2],key)\nlet before=calls\nlet sorted=toList(ys)\n(before,calls,sorted) == (0,3,[1,2,3])",
        "([int(2),2.0,3,2] | distinct | toList) == [int(2),3]",
        "([{x:1,y:2},{y:2,x:1}] | distinct | toList) == [{x:1,y:2}]",
        "(['aa','b','cc'] | distinctBy(x => len(x)) | toList) == ['aa','b']",
        "let a=[{id:2},{id:1},{id:2}]\nlet b=[(2,'x'),(2,'y'),(3,'z')]\n(a | joinBy(b, x=>x.id, y=>y[0], (x,y)=>y[1]) | toList) == ['x','y','x','y']",
        "toList(joinBy(iter([1,2]),iter([2,3]),x=>x,y=>y)) == [(2,2)]",
        "join(['x','y'], ',') == 'x,y'",
    ] {
        check(script)
    }
}

#[test]
fn stream_stages_restart_and_do_not_prefetch() {
    for script in [
        "([0,1,2] | skip(1) | take(1) | toList) == [1]",
        "([] | skip(3) | toList) == []",
        "([1,2] | take(99) | toList) == [1,2]",
        "let s=range_iter(0,1000000000) | skip(2) | take(2)\n(collect(s,9),collect(s,9)) == ([2,3],[2,3])",
        "(iter([1,2,3]) | take(2) | flat_map(x=>[x,x]) | collect(8)) == [1,1,2,2]",
        "(iter([1,2]) | flat_map(x=>[x,x]) | take(3) | collect(9)) == [1,1,2]",
        "(iter([1,2,3]) | take(1) | filter(x=>false) | collect(4)) == []",
        "mut calls=0\nfn touch(x) {calls+=1; return x}\nlet s=range_iter(0,1000000000) | map(touch) | distinct | take(0)\n(collect(s,10),calls)==([],0)",
        "let s=iter([1,1,2,3,2]) | distinctBy(x=>x%2) | take(2)\n(collect(s,5),collect(s,5))==([1,2],[1,2])",
    ] {
        check(script)
    }
}

#[test]
fn aggregates_select_values_and_handle_empty_sources() {
    for script in [
        "(sum([]),average([]),min([]),max([])) == (0,None(),None(),None())",
        "(range_iter(1,5) | sum) == 10",
        "sum([2,3], x=>x*x)==13",
        "average([1e308,1e308])==Some(1e308)",
        "average([1e308,-1e308])==Some(0)",
        "average([2,4,6])==Some(4)",
        "average([1,2],x=>x*3)==Some(4.5)",
        "min(['z','a'])==Some('a')",
        "max([int('9007199254740993'),9007199254740992])==Some(int('9007199254740993'))",
        "minBy(['aa','b','c'],x=>len(x))==Some('b')",
        "maxBy(['aa','b','cc'],x=>len(x))==Some('aa')",
        "([1,2,3] | fold(10,(acc,x)=>acc+x))==16",
    ] {
        check(script)
    }
}

#[test]
fn invalid_arguments_are_rejected_in_both_engines() {
    for script in [
        "joinBy([],42,x=>x,x=>x)",
        "sum([int('9223372036854775807'),int(1)])",
        "take([], -1)",
        "skip([], 0.5)",
        "distinctBy([], 42)",
        "orderBy([], (x,y)=>0)",
        "sum(['3'])",
        "min([x=>x])",
        "joinBy([], [], x=>x, y=>y, x=>x)",
        "distinct([x=>x]) | toList",
    ] {
        assert!(evaluate(script, 500).is_err(), "{script}");
        #[cfg(feature = "vm")]
        assert!(
            themoretheless_tokenizer_rush::evaluate_bytecode(script, 500).is_err(),
            "{script}"
        );
    }
}

#[cfg(feature = "vm")]
#[test]
fn lazy_distinct_respects_heap_and_collection_limits() {
    use themoretheless_tokenizer_rush::{BytecodeProgram, ExecutionLimits};
    let p = BytecodeProgram::compile("range_iter(0,10000) | distinct | sum").unwrap();
    let limits = ExecutionLimits {
        max_collection_items: 2,
        ..ExecutionLimits::new(10000)
    };
    assert_eq!(
        p.execute_with_limits(limits, None).unwrap_err().message,
        "Collection item limit exceeded"
    );
    let limits = ExecutionLimits {
        max_heap_bytes: 1024,
        ..ExecutionLimits::new(10000)
    };
    assert_eq!(
        p.execute_with_limits(limits, None).unwrap_err().message,
        "Heap limit exceeded"
    );
}
