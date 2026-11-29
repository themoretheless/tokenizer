//> lookupOr({a:null},'a',3) ==> null
fn lookupOr(record, key, fallback) {
    let Some(v) = get(record, key) else {
        return fallback;
    }
    return v;
}

//> requireKey({a:7},'a') ==> 7
fn requireKey(record, key) {
    assert(get(record, key) != None());
    return record[key];
}

//> pick({a:1,b:2},['b','c']) ==> {b:2}
fn pick(record, fields) {
    mut out = [];
    for k in fields {
        (match get(record, k) {
            Some(v) => out = toList(concat(out, [(k, v)])),
            None => null,
        });
    }
    return fromEntries(out);
}

//> omit({a:1,b:2},['b']) ==> {a:1}
fn omit(record, fields) {
    let ks = toList(fields);
    return fromEntries(toList(filter(entries(record), (p) => indexOf(ks, p[0]) == None())));
}

//> assoc({a:2},'b',3) ==> {a:2,b:3}
fn assoc(record, k, v) {
    return fromEntries(toList(append(toList(entries(record)), (k, v))));
}

//> renameKey({a:1,b:2},'a','x') ==> {b:2,x:1}
fn renameKey(record, old, newKey) {
    let Some(v) = get(record, old) else {
        return record;
    }
    if old == newKey {
        return record;
    }
    assert(get(record, newKey) == None());
    return assoc(omit(record, [old]), newKey, v);
}

//> mergeRecords([{a:1,b:2},{a:3}]) ==> {a:3,b:2}
fn mergeRecords(xs) {
    mut pairs = [];
    for row in xs {
        (pairs = toList(concat(pairs, toList(entries(row)))));
    }
    return fromEntries(pairs);
}

//> defaults({a:null},{a:1,b:2}) ==> {a:null,b:2}
fn defaults(record, fallback) {
    return mergeRecords([fallback, record]);
}

//> mergeWith({a:2,b:1},{a:3,c:4},(x,y)=>x+y) ==> {a:5,b:1,c:4}
fn mergeWith(xs, ys, f) {
    mut a = xs;
    for p in entries(ys) {
        let v = match get(a, p[0]) {
            Some(x) => f(x, p[1]),
            None => p[1],
        };
        (a = assoc(a, p[0], v));
    }
    return a;
}

//> mapValues({a:2,b:3},v=>v*v) ==> {a:4,b:9}
fn mapValues(record, f) {
    return fromEntries(toList(map(entries(record), (p) => (p[0], f(p[1])))));
}

//> mapKeys({a:2},k=>to_upper(k)) ==> {A:2}
fn mapKeys(record, f) {
    return fromEntries(toList(map(entries(record), (p) => (f(p[0]), p[1]))));
}

//> invertRecord({x:'a',y:'b'}) ==> {a:'x',b:'y'}
fn invertRecord(record) {
    return fromEntries(toList(map(entries(record), (p) => (p[1], p[0]))));
}

//> getPath({a:{b:[3]}},['a','b',0]) ==> Some(3)
fn getPath(record, path) {
    mut v = record;
    for k in path {
        let Some(next) = get(v, k) else {
            return None();
        }
        (v = next);
    }
    return Some(v);
}

//> setPath({a:{b:1}},['a','b'],2) ==> {a:{b:2}}
fn setPath(record, path, value) {
    let p = toList(path);
    if len(p) == 0 {
        return value;
    }
    let child = lookupOr(record, p[0], {});
    return assoc(record, p[0], setPath(child, toList(skip(p, 1)), value));
}

//> deepMerge({a:{x:1}},{a:{y:2}}) ==> {a:{x:1,y:2}}
fn deepMerge(xs, ys) {
    if countRecord([xs, ys]) != 2 {
        return ys;
    }
    return mergeWith(xs, ys, (a, b) => deepMerge(a, b));
}

//> flattenPaths({a:{b:2},z:3}) ==> [(['a','b'],2),(['z'],3)]
// sequence
fn flattenPaths(record) {
    fn emit(p) {
        mut out = [];
        if countRecord([p[1]]) == 1 and len(p[1]) > 0 {
            for q in flattenPaths(p[1]) {
                (out = toList(concat(out, [(toList(prepend(q[0], p[0])), q[1])])));
            }
        } else {
            (out = toList(concat(out, [([p[0]], p[1])])));
        }
        return out;
    }
    return flat_map(entries(record), emit);
}

//> unflattenPaths([(['a','b'],2),(['x'],1)]) ==> {a:{b:2},x:1}
fn unflattenPaths(xs) {
    mut out = {};
    for p in xs {
        (out = setPath(out, p[0], p[1]));
    }
    return out;
}

//> recordDiff({a:1,b:2},{a:3,c:4}) ==> [('a',Some(1),Some(3)),('b',Some(2),None()),('c',None(),Some(4))]
// sequence
fn recordDiff(xs, ys) {
    fn emit(k) {
        mut out = [];
        let a = get(xs, k);
        let b = get(ys, k);
        if a != b {
            (out = toList(concat(out, [(k, a, b)])));
        }
        return out;
    }
    return flat_map(toList(union(toList(keys(xs)), toList(keys(ys)))), emit);
}

//> column([{x:1},{x:2}],'x') ==> [1,2]
// sequence
fn column(rows, key) {
    fn emit(row) {
        return row[key];
    }
    return map(rows, emit);
}

//> project([{a:1,b:2}],['b']) ==> [{b:2}]
// sequence
fn project(rows, fields) {
    let ks = toList(fields);
    return map(toList(rows), (r) => pick(r, ks));
}

//> withColumn([{x:2}],'y',r=>r.x*3) ==> [{x:2,y:6}]
// sequence
fn withColumn(rows, name, f) {
    return map(toList(rows), (r) => assoc(r, name, f(r)));
}

//> tableSchema([{a:1},{b:2,a:3}]) ==> ['a','b']
// sequence
fn tableSchema(rows) {
    mut fields = [];
    for row in rows {
        (fields = toList(union(fields, toList(keys(row)))));
    }
    return fields;
}

//> toColumns([{x:1,y:2},{x:3}]) ==> {x:[1,3],y:[2,null]}
fn toColumns(rows) {
    let a = toList(rows);
    let ks = toList(tableSchema(a));
    return fromEntries(toList(map(ks, (k) => (k, toList(map(a, (r) => lookupOr(r, k, null)))))));
}

//> fromColumns({x:[1,2],y:[3,4]}) ==> [{x:1,y:3},{x:2,y:4}]
// sequence
fn fromColumns(cols) {
    let ks = toList(keys(cols));
    if len(ks) == 0 {
        return [];
    }
    let n = len(cols[ks[0]]);
    assert(all(ks, (k) => len(cols[k]) == n));
    mut rows = [];
    for i in range_iter(0, n) {
        (rows = toList(concat(rows, [fromEntries(toList(map(ks, (k) => (k, cols[k][i]))))])));
    }
    return rows;
}

//> fromRows([[1,2],[3,4]],['a','b']) ==> [{a:1,b:2},{a:3,b:4}]
// sequence
fn fromRows(rows, headers) {
    let ks = toList(headers);
    assert(isUnique(ks));
    fn emit(row) {
        assert(len(row) == len(ks));
        return fromEntries(toList(zip(ks, row)));
    }
    return map(rows, emit);
}

//> toRows([{a:1,b:2}],['b','a']) ==> [[2,1]]
// sequence
fn toRows(rows, headers) {
    let ks = toList(headers);
    return map(toList(rows), (r) => toList(map(ks, (k) => r[k])));
}

//> indexBy([{id:'a',v:2}],r=>r.id) ==> {a:{id:'a',v:2}}
fn indexBy(rows, f) {
    mut out = [];
    for row in rows {
        (out = toList(concat(out, [(f(row), row)])));
    }
    return fromEntries(out);
}

//> uniqueIndex([{id:'a'}],r=>r.id) ==> Some({a:{id:'a'}})
fn uniqueIndex(rows, f) {
    mut pairs = [];
    mut seen = [];
    for row in rows {
        let k = f(row);
        if indexOf(seen, k) != None() {
            return None();
        }
        (seen = toList(concat(seen, [k])));
        (pairs = toList(concat(pairs, [(k, row)])));
    }
    return Some(fromEntries(pairs));
}

//> groupPairs([2,3,4],x=>x%2) ==> [(0,[2,4]),(1,[3])]
// sequence
fn groupPairs(xs, f) {
    let tagged = toList(map(toList(xs), (x) => (f(x), x)));
    let ks = toList(distinct(map(tagged, (p) => p[0])));
    fn emit(k) {
        return (k, toList(map(filter(tagged, (p) => p[0] == k), (p) => p[1])));
    }
    return map(ks, emit);
}

//> summarize([1,2,3],x=>x%2,sum) ==> [(1,4),(0,2)]
// sequence
fn summarize(xs, key, aggregate) {
    return map(groupPairs(xs, key), (p) => (p[0], aggregate(p[1])));
}

//> countBy(['aa','b','cc'],len) ==> [(2,2),(1,1)]
// sequence
fn countBy(xs, key) {
    return frequencies(toList(map(toList(xs), key)));
}

//> melt([{id:1,x:2,y:3}],['id'],['x','y']) ==> [{id:1,variable:'x',value:2},{id:1,variable:'y',value:3}]
// sequence
fn melt(rows, idFields, valueFields) {
    let ids = toList(idFields);
    let vs = toList(valueFields);
    fn emit(row) {
        mut out = [];
        for k in vs {
            (out = toList(concat(out, [mergeRecords([pick(row, ids), {variable: k, value: row[k]}])])));
        }
        return out;
    }
    return flat_map(rows, emit);
}

//> pivot([{id:1,k:'x',v:3},{id:1,k:'y',v:4}],['id'],'k','v') ==> [{id:1,x:3,y:4}]
// sequence
fn pivot(rows, idFields, nameField, valueField) {
    let ids = toList(idFields);
    fn emit(p) {
        mut row = p[0];
        for x in p[1] {
            assert(get(row, x[nameField]) == None());
            (row = assoc(row, x[nameField], x[valueField]));
        }
        return row;
    }
    return map(groupPairs(rows, (r) => pick(r, ids)), emit);
}

//> explode([{id:1,x:[2,3]}],'x') ==> [{id:1,x:2},{id:1,x:3}]
// sequence
fn explode(rows, field) {
    fn emit(row) {
        mut out = [];
        for v in row[field] {
            (out = toList(concat(out, [assoc(row, field, v)])));
        }
        return out;
    }
    return flat_map(rows, emit);
}

//> semiJoin([1,2,2,3],[2,4],x=>x,y=>y) ==> [2,2]
// sequence
fn semiJoin(xs, ys, lkey, rkey) {
    let ks = toList(distinct(map(toList(ys), rkey)));
    return filter(toList(xs), (x) => indexOf(ks, lkey(x)) != None());
}

//> antiJoin([1,2,1],[2],x=>x,y=>y) ==> [1,1]
// sequence
fn antiJoin(xs, ys, lkey, rkey) {
    let ks = toList(distinct(map(toList(ys), rkey)));
    return filter(toList(xs), (x) => indexOf(ks, lkey(x)) == None());
}

//> groupJoin([1,2],[2,2,3],x=>x,y=>y) ==> [(1,[]),(2,[2,2])]
// sequence
fn groupJoin(xs, ys, lkey, rkey) {
    let groups = toList(groupPairs(ys, rkey));
    fn emit(x) {
        let k = lkey(x);
        let matches = match first(groups, (p) => p[0] == k) {
            Some(p) => p[1],
            None => [],
        };
        return (x, matches);
    }
    return map(xs, emit);
}

//> leftJoin([1,2],[2],x=>x,y=>y) ==> [(1,None()),(2,Some(2))]
// sequence
fn leftJoin(xs, ys, lkey, rkey) {
    fn emit(p) {
        mut out = [];
        if len(p[1]) == 0 {
            (out = toList(concat(out, [(p[0], None())])));
        } else {
            for y in p[1] {
                (out = toList(concat(out, [(p[0], Some(y))])));
            }
        }
        return out;
    }
    return flat_map(groupJoin(xs, ys, lkey, rkey), emit);
}

//> fullJoin([1,2],[2,3],x=>x,y=>y) ==> [(Some(1),None()),(Some(2),Some(2)),(None(),Some(3))]
// sequence
fn fullJoin(xs, ys, lkey, rkey) {
    let a = toList(xs);
    let b = toList(ys);
    let l = toList(map(leftJoin(a, b, lkey, rkey), (p) => (Some(p[0]), p[1])));
    return toList(concat(l, toList(map(antiJoin(b, a, rkey, lkey), (y) => (None(), Some(y))))));
}

//> asOfJoin([1,4,7],[2,5],x=>x,y=>y) ==> [(1,None()),(4,Some(2)),(7,Some(5))]
// sequence
fn asOfJoin(xs, ys, lkey, rkey) {
    let b = toList(orderBy(ys, rkey));
    let ks = toList(map(b, rkey));
    fn emit(x) {
        let i = upperBound(ks, lkey(x));
        let y = if i == 0 { None() } else { Some(b[i - 1]) };
        return (x, y);
    }
    return map(xs, emit);
}

//> crossTab([(1,'a'),(1,'a'),(2,'b')],p=>p[0],p=>p[1]) ==> [((1,'a'),2),((2,'b'),1)]
// sequence
fn crossTab(rows, rkey, ckey) {
    return frequencies(toList(map(toList(rows), (r) => (rkey(r), ckey(r)))));
}

//> groupTransform([1,2,3],x=>x%2,sum) ==> [4,2,4]
// sequence
fn groupTransform(rows, key, f) {
    let a = toList(rows);
    let totals = toList(summarize(a, key, f));
    mut out = [];
    for row in a {
        let k = key(row);
        let Some(p) = first(totals, (x) => x[0] == k) else {
            return [];
        }
        (out = toList(concat(out, [p[1]])));
    }
    return out;
}
