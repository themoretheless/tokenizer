//> reverse([1,2,3]) ==> [3,2,1]
// sequence
fn reverse(xs) {
    let a = toList(xs);
    fn emit(i) {
        return a[len(a) - 1 - i];
    }
    return map(range_iter(0, len(a)), emit);
}

//> append([1],2) ==> [1,2]
// sequence
fn append(xs, x) {
    return concat(xs, [x]);
}

//> prepend([2],1) ==> [1,2]
// sequence
fn prepend(xs, x) {
    return concat([x], xs);
}

//> slice([0,1,2,3],1,3) ==> [1,2]
// sequence
fn slice(xs, start, end) {
    assert(start >= 0 and end >= start);
    return iter(xs) | skip(start) | take(end - start);
}

//> stride([1,2,3,4,5],2) ==> [1,3,5]
// sequence
fn stride(xs, n) {
    assert(n > 0 and n % 1 == 0);
    mut i = 0;
    fn emit(x) {
        mut out = [];
        if i % n == 0 {
            (out = toList(concat(out, [x])));
        }
        (i += 1);
        return out;
    }
    return flat_map(xs, emit);
}

//> enumerate(['a','b']) ==> [(0,'a'),(1,'b')]
// sequence
fn enumerate(xs) {
    mut index = - 1;
    fn emit(x) {
        (index += 1);
        return (index, x);
    }
    return map(xs, emit);
}

//> last([1,2]) ==> Some(2)
fn last(xs) {
    mut out = None();
    for x in xs {
        (out = Some(x));
    }
    return out;
}

//> single([7]) ==> Some(7)
fn single(xs) {
    mut n = 0;
    mut out = None();
    for x in xs {
        (n += 1);
        if n > 1 {
            return None();
        }
        (out = Some(x));
    }
    return out;
}

//> elementAt(range_iter(1,9),2) ==> Some(3)
fn elementAt(xs, n) {
    return iter(xs) | skip(n) | first;
}

//> indexOf([8,9,8],9) ==> Some(1)
fn indexOf(xs, v) {
    mut i = 0;
    for x in xs {
        if x == v {
            return Some(i);
        }
        (i += 1);
    }
    return None();
}

//> lastIndexOf([8,9,8],8) ==> Some(2)
fn lastIndexOf(xs, v) {
    mut i = 0;
    mut found = None();
    for x in xs {
        if x == v {
            (found = Some(i));
        }
        (i += 1);
    }
    return found;
}

//> indicesOf([8,9,8],8) ==> [0,2]
// sequence
fn indicesOf(xs, v) {
    mut i = 0;
    fn emit(x) {
        mut out = [];
        if x == v {
            (out = toList(concat(out, [i])));
        }
        (i += 1);
        return out;
    }
    return flat_map(xs, emit);
}

//> insertAt([1,3],1,2) ==> [1,2,3]
// sequence
fn insertAt(xs, n, v) {
    return splice(xs, n, 0, [v]);
}

//> removeAt([1,2,3],1) ==> [1,3]
// sequence
fn removeAt(xs, n) {
    let a = toList(xs);
    assert(n >= 0 and n < len(a));
    return toList(concat(take(a, n), toList(skip(a, n + 1))));
}

//> replaceAt([1,2],0,8) ==> [8,2]
// sequence
fn replaceAt(xs, n, v) {
    mut a = toList(xs);
    (a[n] = v);
    return a;
}

//> splice([1,2,3],1,1,[8,9]) ==> [1,8,9,3]
// sequence
fn splice(xs, n, k, items) {
    assert(n >= 0 and n % 1 == 0 and k >= 0 and k % 1 == 0);
    mut i = 0;
    fn edit(p) {
        let Some(x) = p else {
            assert(i >= n);
            return if i == n { items } else { [] };
        };
        let j = i;
        i += 1;
        if j == n {
            return if k == 0 { concat(items, [x]) } else { items };
        }
        return if j < n or j >= n + k { [x] } else { [] };
    }
    return flat_map(concat(map(xs, Some), [None()]), edit);
}

//> swapAt([1,2,3],0,2) ==> [3,2,1]
// sequence
fn swapAt(xs, i, j) {
    mut a = toList(xs);
    let v = a[i];
    (a[i] = a[j]);
    (a[j] = v);
    return a;
}

//> moveAt(['a','b','c'],0,2) ==> ['b','c','a']
// sequence
fn moveAt(xs, from, to) {
    let a = toList(xs);
    return insertAt(toList(removeAt(a, from)), to, a[from]);
}

//> rotateLeft([1,2,3],4) ==> [2,3,1]
// sequence
fn rotateLeft(xs, n) {
    let a = toList(xs);
    if len(a) == 0 {
        return [];
    }
    let k = (n % len(a) + len(a)) % len(a);
    return toList(concat(skip(a, k), toList(take(a, k))));
}

//> rotateRight([1,2,3],1) ==> [3,1,2]
// sequence
fn rotateRight(xs, n) {
    return rotateLeft(xs, - n);
}

//> takeLast([1,2,3],2) ==> [2,3]
// sequence
fn takeLast(xs, n) {
    let a = toList(xs);
    assert(n >= 0 and n % 1 == 0);
    if n >= len(a) {
        return a;
    }
    return skip(a, len(a) - n);
}

//> skipLast([1,2,3],2) ==> [1]
// sequence
fn skipLast(xs, n) {
    assert(n >= 0 and n % 1 == 0);
    return map(window(xs, n + 1), (w) => w[0]);
}

//> splitAt([1,2,3],1) ==> ([1],[2,3])
fn splitAt(xs, n) {
    let a = toList(xs);
    return (toList(take(a, n)), toList(skip(a, n)));
}

//> intersperse([1,2,3],0) ==> [1,0,2,0,3]
// sequence
fn intersperse(xs, sep) {
    mut first = true;
    fn emit(x) {
        if first {
            (first = false);
            return [x];
        }
        return [sep, x];
    }
    return flat_map(xs, emit);
}

//> interleave([1,2,3],[8,9]) ==> [1,8,2,9,3]
// sequence
fn interleave(xs, ys) {
    return flat_map(zipLongest(map(xs, Some), map(ys, Some), None()), (p) => choose([p[0], p[1]], (v) => v));
}

//> unzip([(1,2),(3,4)]) ==> ([1,3],[2,4])
fn unzip(xs) {
    mut a = [];
    mut b = [];
    for p in xs {
        (a = toList(concat(a, [p[0]])));
        (b = toList(concat(b, [p[1]])));
    }
    return (a, b);
}

//> zipWith([1,2],[3,4],(x,y)=>x+y) ==> [4,6]
// sequence
fn zipWith(xs, ys, f) {
    return zip(xs, ys) | map((p) => f(p[0], p[1]));
}

//> cartesian([1,2],['a','b']) ==> [(1,'a'),(1,'b'),(2,'a'),(2,'b')]
// sequence
fn cartesian(xs, ys) {
    return flat_map(xs, (x) => map(ys, (y) => (x, y)));
}

//> flatten([[1,2],[],[3]]) ==> [1,2,3]
// sequence
fn flatten(xs) {
    return flat_map(xs, (row) => row);
}

//> repeatEach(['a','b'],2) ==> ['a','a','b','b']
// sequence
fn repeatEach(xs, n) {
    assert(n >= 0 and n % 1 == 0);
    return flat_map(xs, (x) => map(range(0, n), (i) => x));
}

//> tile([1,2],2) ==> [1,2,1,2]
// sequence
fn tile(xs, n) {
    assert(n >= 0 and n % 1 == 0);
    return flat_map(range(0, n), (i) => xs);
}

//> padStart([2],3,0) ==> [0,0,2]
// sequence
fn padStart(xs, n, fill) {
    let a = toList(xs);
    return toList(concat(range(0, n - len(a)) | map((i) => fill) | toList, a));
}

//> padEnd([2],3,0) ==> [2,0,0]
// sequence
fn padEnd(xs, n, fill) {
    mut size = 0;
    fn emit(p) {
        let Some(x) = p else {
            return map(range(0, n - size), (i) => fill);
        }
        (size += 1);
        return [x];
    }
    return flat_map(concat(map(xs, Some), [None()]), emit);
}

//> padCenter([2],4,0) ==> [0,2,0,0]
// sequence
fn padCenter(xs, n, fill) {
    let a = toList(xs);
    if n <= len(a) {
        return a;
    }
    return padEnd(toList(padStart(a, len(a) + int((n - len(a)) / 2), fill)), n, fill);
}

//> truncate([1,2,3,4],3,0) ==> [1,2,0]
// sequence
fn truncate(xs, n, marker) {
    assert(n >= 0 and n % 1 == 0);
    if n == 0 {
        return [];
    }
    let a = iter(xs) | take(n + 1) | collect(n + 1);
    if len(a) <= n {
        return a;
    }
    return append(toList(take(a, n - 1)), marker);
}

//> defaultIfEmpty([],8) ==> [8]
// sequence
fn defaultIfEmpty(xs, v) {
    mut empty = true;
    fn emit(p) {
        let Some(x) = p else {
            return if empty { [v] } else { [] };
        }
        (empty = false);
        return [x];
    }
    return flat_map(concat(map(xs, Some), [None()]), emit);
}

//> startsWithSequence([1,2,3],[1,2]) ==> true
fn startsWithSequence(xs, prefix) {
    let p = toList(prefix);
    return (iter(xs) | take(len(p)) | collect(len(p))) == p;
}

//> endsWithSequence([1,2,3],[2,3]) ==> true
fn endsWithSequence(xs, suffix) {
    let p = toList(suffix);
    return toList(takeLast(xs, len(p))) == p;
}

//> sequenceEqual([1,2],range_iter(1,3)) ==> true
fn sequenceEqual(xs, ys) {
    return toList(xs) == toList(ys);
}

//> isSubsequence([1,2,3,4],[1,3,4]) ==> true
fn isSubsequence(xs, pattern) {
    let p = toList(pattern);
    mut i = 0;
    if len(p) == 0 {
        return true;
    }
    for x in xs {
        if x == p[i] {
            (i += 1);
            if i == len(p) {
                return true;
            }
        }
    }
    return false;
}

//> findSlice([1,2,3,2],[2,3]) ==> Some(1)
fn findSlice(xs, pattern) {
    let a = toList(xs);
    let p = toList(pattern);
    for i in range_iter(0, len(a) - len(p) + 1) {
        if toList(slice(a, i, i + len(p))) == p {
            return Some(i);
        }
    }
    return None();
}

//> commonPrefix([1,2,3],[1,2,8]) ==> [1,2]
// sequence
fn commonPrefix(xs, ys) {
    let b = toList(ys);
    mut out = [];
    for x in xs {
        if len(out) >= len(b) or x != b[len(out)] {
            break;
        }
        (out = toList(concat(out, [x])));
    }
    return out;
}

//> commonSuffix([3,2,1],[8,2,1]) ==> [2,1]
// sequence
fn commonSuffix(xs, ys) {
    return reverse(toList(commonPrefix(toList(reverse(xs)), toList(reverse(ys)))));
}

//> prefixes([1,2]) ==> [[],[1],[1,2]]
// sequence
fn prefixes(xs) {
    return scan(xs, [], (prefix, x) => toList(concat(prefix, [x])));
}

//> suffixes([1,2]) ==> [[1,2],[2],[]]
// sequence
fn suffixes(xs) {
    let a = toList(xs);
    return range(0, len(a) + 1) | map((i) => toList(skip(a, i)));
}

//> subarrays([1,2]) ==> [[1],[1,2],[2]]
// sequence
fn subarrays(xs) {
    let a = toList(xs);
    fn emit(i) {
        mut out = [];
        for j in range_iter(i + 1, len(a) + 1) {
            (out = toList(concat(out, [toList(slice(a, i, j))])));
        }
        return out;
    }
    return flat_map(range_iter(0, len(a)), emit);
}

//> gather(['a','b','c'],[2,0,2]) ==> ['c','a','c']
// sequence
fn gather(xs, indices) {
    let a = toList(xs);
    fn emit(i) {
        return a[i];
    }
    return map(indices, emit);
}

//> scatter([0,0,0],[2,0],[5,6]) ==> [6,0,5]
// sequence
fn scatter(xs, indices, values) {
    mut a = toList(xs);
    let ix = toList(indices);
    let vs = toList(values);
    assert(len(ix) == len(vs));
    for i in range_iter(0, len(ix)) {
        (a[ix[i]] = vs[i]);
    }
    return a;
}

//> compress([1,2,3],[true,false,true]) ==> [1,3]
// sequence
fn compress(xs, mask) {
    fn select(p) {
        let Some(x) = p[0] else {
            assert(false);
            return [];
        }
        let Some(keep) = p[1] else {
            assert(false);
            return [];
        }
        return if keep { [x] } else { [] };
    }
    return flat_map(zipLongest(map(xs, Some), map(mask, Some), None()), select);
}

//> expandMask([5,6],[true,false,true],0) ==> [5,0,6]
// sequence
fn expandMask(xs, mask, fill) {
    let a = toList(xs);
    mut i = 0;
    mut out = [];
    for b in mask {
        if b {
            (out = toList(concat(out, [a[i]])));
            (i += 1);
        } else {
            (out = toList(concat(out, [fill])));
        }
    }
    assert(i == len(a));
    return out;
}

//> partition([1,2,3],x=>x>1) ==> ([2,3],[1])
fn partition(xs, f) {
    mut yes = [];
    mut no = [];
    for x in xs {
        if f(x) {
            (yes = toList(concat(yes, [x])));
        } else {
            (no = toList(concat(no, [x])));
        }
    }
    return (yes, no);
}

//> spanWhile([1,2,0,3],x=>x>0) ==> ([1,2],[0,3])
fn spanWhile(xs, f) {
    let a = toList(xs);
    mut i = 0;
    for x in a {
        if ! f(x) {
            break;
        }
        (i += 1);
    }
    return splitAt(a, i);
}

//> splitOn([0,1,0,0,2],0) ==> [[],[1],[],[2]]
// sequence
fn splitOn(xs, sep) {
    mut row = [];
    fn emit(p) {
        let Some(x) = p else {
            return [row];
        }
        if x == sep {
            let finished = row;
            (row = []);
            return [finished];
        }
        (row = toList(concat(row, [x])));
        return [];
    }
    return flat_map(concat(map(xs, Some), [None()]), emit);
}

//> splitWhen([1,2,4,1],(a,b)=>b<a) ==> [[1,2,4],[1]]
// sequence
fn splitWhen(xs, f) {
    mut row = [];
    fn emit(p) {
        let Some(x) = p else {
            return if len(row) > 0 { [row] } else { [] };
        }
        if len(row) > 0 and f(row[len(row) - 1], x) {
            let finished = row;
            (row = [x]);
            return [finished];
        }
        (row = toList(concat(row, [x])));
        return [];
    }
    return flat_map(concat(map(xs, Some), [None()]), emit);
}

//> dedupAdjacent([1,1,2,1,1]) ==> [1,2,1]
// sequence
fn dedupAdjacent(xs) {
    mut first = true;
    mut prev = null;
    fn keep(x) {
        let changed = first or x != prev;
        (first = false);
        (prev = x);
        return changed;
    }
    return filter(xs, keep);
}

//> runLengths(['a','a','b']) ==> [('a',2),('b',1)]
// sequence
fn runLengths(xs) {
    return map(splitWhen(xs, (x, y) => x != y), (row) => (row[0], len(row)));
}

//> decodeRuns([('a',2),('b',1)]) ==> ['a','a','b']
// sequence
fn decodeRuns(xs) {
    fn emit(p) {
        mut out = [];
        assert(p[1] >= 0 and p[1] % 1 == 0);
        for i in range_iter(0, p[1]) {
            (out = toList(concat(out, [p[0]])));
        }
        return out;
    }
    return flat_map(xs, emit);
}

//> groupAdjacent([1,3,2,4,5],x=>x%2) ==> [[1,3],[2,4],[5]]
// sequence
fn groupAdjacent(xs, key) {
    let tagged = map(xs, (x) => (key(x), x));
    return map(splitWhen(tagged, (a, b) => a[0] != b[0]), (row) => toList(map(row, (p) => p[1])));
}

//> mapIndexed([5,6],(i,x)=>i+x) ==> [5,7]
// sequence
fn mapIndexed(xs, f) {
    mut index = - 1;
    fn emit(x) {
        (index += 1);
        return f(index, x);
    }
    return map(xs, emit);
}

//> foldRight([1,2,3],0,(x,a)=>x-a) ==> 2
fn foldRight(xs, seed, f) {
    mut acc = seed;
    for x in reverse(xs) {
        (acc = f(x, acc));
    }
    return acc;
}

//> reduce([2,3,4],(a,x)=>a*x) ==> Some(24)
fn reduce(xs, f) {
    mut n = 0;
    mut acc = null;
    for x in xs {
        if n == 0 {
            (acc = x);
        } else {
            (acc = f(acc, x));
        }
        (n += 1);
    }
    if n == 0 {
        return None();
    }
    return Some(acc);
}

//> scan([2,3],1,(a,x)=>a*x) ==> [1,2,6]
// sequence
fn scan(xs, seed, f) {
    mut acc = seed;
    fn emit(x) {
        (acc = f(acc, x));
        return acc;
    }
    return concat([seed], map(xs, emit));
}

//> scanRight([1,2,3],0,(x,a)=>x+a) ==> [6,5,3,0]
// sequence
fn scanRight(xs, seed, f) {
    mut acc = seed;
    mut out = [seed];
    for x in reverse(xs) {
        (acc = f(x, acc));
        (out = toList(concat(out, [acc])));
    }
    return reverse(out);
}

//> mapAccum([2,3],0,(a,x)=>(a+x,a)) ==> (5,[0,2])
fn mapAccum(xs, seed, f) {
    mut acc = seed;
    mut out = [];
    for x in xs {
        let p = f(acc, x);
        (acc = p[0]);
        (out = toList(concat(out, [p[1]])));
    }
    return (acc, out);
}

//> choose([1,2,3],x=>if x>1 {Some(x*2)} else {None()}) ==> [4,6]
// sequence
fn choose(xs, f) {
    return flat_map(xs, (x) => match f(x) {
        Some(y) => [y],
        None => [],
    });
}

//> partitionResults([Ok(2),Err('x'),Ok(3)]) ==> ([2,3],['x'])
fn partitionResults(xs) {
    mut ok = [];
    mut err = [];
    for x in xs {
        (match x {
            Ok(v) => ok = toList(concat(ok, [v])),
            Err(e) => err = toList(concat(err, [e])),
        });
    }
    return (ok, err);
}

//> sequenceOptions([Some(1),Some(2)]) ==> Some([1,2])
fn sequenceOptions(xs) {
    mut a = [];
    for x in xs {
        let Some(v) = x else {
            return None();
        }
        (a = toList(concat(a, [v])));
    }
    return Some(a);
}

//> sequenceResults([Ok(1),Err('x'),Ok(2)]) ==> Err('x')
fn sequenceResults(xs) {
    mut out = [];
    for x in xs {
        let Ok(v) = x else {
            return x;
        }
        (out = toList(concat(out, [v])));
    }
    return Ok(out);
}

//> forEach([1,2],x=>x+1) ==> null
fn forEach(xs, f) {
    for x in xs {
        f(x);
    }
    return null;
}
