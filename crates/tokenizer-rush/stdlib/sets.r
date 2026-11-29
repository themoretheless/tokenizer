//> symmetricDifference([3,2,2],[2,1]) ==> [3,1]
// sequence
fn symmetricDifference(xs, ys) {
    let a = toList(distinct(toList(xs)));
    let b = toList(distinct(toList(ys)));
    return toList(concat(toList(except(a, b)), toList(except(b, a))));
}

//> isSubset([2,2],[1,2]) ==> true
fn isSubset(xs, ys) {
    return len(toList(except(xs, ys))) == 0;
}

//> isDisjoint([1,2],[3,4]) ==> true
fn isDisjoint(xs, ys) {
    return len(toList(intersect(xs, ys))) == 0;
}

//> setEqual([1,2,1],[2,1]) ==> true
fn setEqual(xs, ys) {
    return len(toList(symmetricDifference(xs, ys))) == 0;
}

//> powerSet([1,2]) ==> [[],[1],[2],[1,2]]
// sequence
fn powerSet(xs) {
    mut history = [[]];
    fn extend(x) {
        let n = len(history);
        fn emit(i) {
            let subset = toList(append(history[i], x));
            (history = toList(append(history, subset)));
            return subset;
        }
        return map(range(0, n), emit);
    }
    return concat([[]], flat_map(distinct(xs), extend));
}

//> occurrences([1,2,1],1) ==> 2
fn occurrences(xs, v) {
    return count(xs, (x) => x == v);
}

//> frequencies(['a','b','a']) ==> [('a',2),('b',1)]
// sequence
fn frequencies(xs) {
    let a = toList(xs);
    return map(distinct(a), (v) => (v, occurrences(a, v)));
}

//> duplicates([1,2,1,3,2]) ==> [1,2]
// sequence
fn duplicates(xs) {
    return frequencies(xs) | filter((p) => p[1] > 1) | map((p) => p[0]);
}

//> singletons([1,2,2,3]) ==> [1,3]
// sequence
fn singletons(xs) {
    return frequencies(xs) | filter((p) => p[1] == 1) | map((p) => p[0]);
}

//> isUnique([1,2,1]) ==> false
fn isUnique(xs) {
    let a = toList(xs);
    return len(toList(distinct(a))) == len(a);
}

//> multisetUnion([1,1,2],[1,2,2]) ==> [1,1,2,2]
// sequence
fn multisetUnion(xs, ys) {
    let a = toList(xs);
    let b = toList(ys);
    fn emit(k) {
        mut out = [];
        let m = occurrences(a, k);
        let n = occurrences(b, k);
        (out = toList(concat(out, toList(repeatEach([k], if m > n { m } else { n })))));
        return out;
    }
    return flat_map(toList(union(a, b)), emit);
}

//> multisetIntersect([1,1,1,2],[1,1,3]) ==> [1,1]
// sequence
fn multisetIntersect(xs, ys) {
    let a = toList(xs);
    let b = toList(ys);
    fn emit(k) {
        mut out = [];
        let m = occurrences(a, k);
        let n = occurrences(b, k);
        (out = toList(concat(out, toList(repeatEach([k], if m < n { m } else { n })))));
        return out;
    }
    return flat_map(toList(intersect(a, b)), emit);
}

//> multisetSubtract([2,1,2,1],[2]) ==> [1,2,1]
// sequence
fn multisetSubtract(xs, ys) {
    mut remaining = toList(ys);
    mut out = [];
    for x in xs {
        (match indexOf(remaining, x) {
            Some(i) => remaining = toList(removeAt(remaining, i)),
            None => out = toList(concat(out, [x])),
        });
    }
    return out;
}

//> multisetEqual([1,1,2],[2,1,1]) ==> true
fn multisetEqual(xs, ys) {
    return toList(orderBy(toList(xs), (x) => x)) == toList(orderBy(toList(ys), (x) => x));
}

//> jaccardSimilarity([1,2,3],[2,3,4]) ==> 0.5
fn jaccardSimilarity(xs, ys) {
    let a = toList(xs);
    let b = toList(ys);
    let u = len(toList(union(a, b)));
    if u == 0 {
        return 1;
    }
    return len(toList(intersect(a, b))) / u;
}

//> diceSimilarity([1,2],[2,3]) ==> 0.5
fn diceSimilarity(xs, ys) {
    let a = toList(distinct(toList(xs)));
    let b = toList(distinct(toList(ys)));
    let n = len(a) + len(b);
    if n == 0 {
        return 1;
    }
    return 2 * len(toList(intersect(a, b))) / n;
}

//> overlapCoefficient([1,2],[1,2,3]) ==> 1
fn overlapCoefficient(xs, ys) {
    let a = toList(distinct(toList(xs)));
    let b = toList(distinct(toList(ys)));
    let n = if len(a) < len(b) { len(a) } else { len(b) };
    if n == 0 {
        return if len(a) == len(b) { 1 } else { 0 };
    }
    return len(toList(intersect(a, b))) / n;
}

//> setPartitions([1,2]) ==> [[[1,2]],[[1],[2]]]
// sequence
fn setPartitions(xs) {
    fn step(parts, x) {
        fn expand(p) {
            let joined = map(range(0, len(p)), (i) => toList(replaceAt(p, i, toList(append(p[i], x)))));
            return append(joined, toList(append(p, [x])));
        }
        return flat_map(parts, expand);
    }
    return fold(distinct(xs), [[]], step);
}

//> membershipMask([1,2,3],[3,1]) ==> [true,false,true]
// sequence
fn membershipMask(xs, ys) {
    let b = toList(ys);
    fn emit(x) {
        return indexOf(b, x) != None();
    }
    return map(xs, emit);
}

//> factorize(['b','a','b']) ==> (['b','a'],[0,1,0])
fn factorize(xs) {
    let a = toList(xs);
    let labels = toList(distinct(a));
    mut codes = [];
    for x in a {
        let Some(i) = indexOf(labels, x) else {
            return ([], []);
        }
        (codes = toList(concat(codes, [i])));
    }
    return (labels, codes);
}

//> oneHot(['b','a'],['a','b']) ==> [[0,1],[1,0]]
// sequence
fn oneHot(xs, labels) {
    let a = toList(labels);
    return map(xs, (x) => toList(map(a, (k) => if k == x { 1 } else { 0 })));
}

//> allEqual([3,3,3]) ==> true
fn allEqual(xs) {
    mut n = 0;
    mut prev = null;
    for x in xs {
        if n > 0 and prev != x {
            return false;
        }
        (prev = x);
        (n += 1);
    }
    return true;
}

//> majority(['a','b','a']) ==> Some('a')
fn majority(xs) {
    let a = toList(xs);
    for p in frequencies(a) {
        if p[1] * 2 > len(a) {
            return Some(p[0]);
        }
    }
    return None();
}

//> modes([2,3,2,3,1]) ==> [2,3]
// sequence
fn modes(xs) {
    let f = toList(frequencies(xs));
    let Some(top) = maxBy(f, (p) => p[1]) else {
        return [];
    }
    return f | filter((p) => p[1] == top[1]) | map((p) => p[0]);
}

//> topFrequent([1,2,1,3,2,1],2) ==> [(1,3),(2,2)]
// sequence
fn topFrequent(xs, n) {
    return frequencies(xs) | orderByDescending((p) => p[1]) | take(n);
}

//> unionAll([[2,1],[1,3],[]]) ==> [2,1,3]
// sequence
fn unionAll(sets) {
    return distinct(flatten(sets));
}

//> intersectAll([[2,1,3],[1,2],[2,4]]) ==> [2]
// sequence
fn intersectAll(sets) {
    mut out = [];
    mut n = 0;
    for s in sets {
        if n == 0 {
            (out = toList(distinct(toList(s))));
        } else {
            (out = toList(intersect(out, s)));
        }
        (n += 1);
    }
    return out;
}

//> invertedIndex([['a','b'],['b']]) ==> [('a',[0]),('b',[0,1])]
// sequence
fn invertedIndex(rows) {
    let a = toList(rows);
    fn emit(token) {
        mut ids = [];
        for i in range_iter(0, len(a)) {
            if indexOf(a[i], token) != None() {
                (ids = toList(concat(ids, [i])));
            }
        }
        return (token, ids);
    }
    return map(unionAll(a), emit);
}
