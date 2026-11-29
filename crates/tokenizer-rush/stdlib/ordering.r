//> argsort([8,1,3,1]) ==> [1,3,2,0]
// sequence
fn argsort(xs) {
    return enumerate(xs) | orderBy((p) => p[1]) | map((p) => p[0]);
}

//> inversePermutation([2,0,1]) ==> [1,2,0]
// sequence
fn inversePermutation(xs) {
    let a = toList(xs);
    assert(toList(orderBy(a, (x) => x)) == toList(range(0, len(a))));
    return argsort(a);
}

//> composePermutations([2,0,1],[1,0,2]) ==> [0,2,1]
// sequence
fn composePermutations(xs, ys) {
    let a = toList(xs);
    let b = toList(ys);
    assert(len(a) == len(b));
    toList(inversePermutation(a));
    toList(inversePermutation(b));
    return gather(a, b);
}

//> permutationCycles([1,0,2]) ==> [[0,1],[2]]
// sequence
fn permutationCycles(xs) {
    let a = toList(xs);
    toList(inversePermutation(a));
    mut used = toList(map(a, (x) => false));
    fn emit(i) {
        mut out = [];
        if ! used[i] {
            mut cycle = [];
            mut j = i;
            while ! used[j] {
                (used[j] = true);
                (cycle = toList(concat(cycle, [j])));
                (j = a[j]);
            }
            (out = toList(concat(out, [cycle])));
        }
        return out;
    }
    return flat_map(range_iter(0, len(a)), emit);
}

//> permutationParity([1,0,2]) ==> -1
fn permutationParity(xs) {
    let a = toList(xs);
    return if (len(a) - len(toList(permutationCycles(a)))) % 2 == 0 { 1 } else { - 1 };
}

//> ordinalRanks([9,2,2]) ==> [3,1,2]
// sequence
fn ordinalRanks(xs) {
    return inversePermutation(toList(argsort(xs))) | map((i) => i + 1);
}

//> denseRanks([3,1,1,8]) ==> [2,1,1,3]
// sequence
fn denseRanks(xs) {
    let a = toList(xs);
    let keys = toList(orderBy(distinct(a), (x) => x));
    mut out = [];
    for x in a {
        let Some(i) = indexOf(keys, x) else {
            return [];
        }
        (out = toList(concat(out, [i + 1])));
    }
    return out;
}

//> competitionRanks([3,1,1,8]) ==> [3,1,1,4]
// sequence
fn competitionRanks(xs) {
    let a = toList(xs);
    let sorted = toList(orderBy(a, (x) => x));
    mut out = [];
    for x in a {
        let Some(i) = indexOf(sorted, x) else {
            return [];
        }
        (out = toList(concat(out, [i + 1])));
    }
    return out;
}

//> averageRanks([3,1,1]) ==> [3,1.5,1.5]
// sequence
fn averageRanks(xs) {
    let a = toList(xs);
    let ranks = toList(competitionRanks(a));
    return mapIndexed(a, (i, x) => ranks[i] + (occurrences(a, x) - 1) / 2);
}

//> isSorted([1,1,3]) ==> true
fn isSorted(xs) {
    let a = toList(xs);
    return a == toList(orderBy(a, (x) => x));
}

//> lowerBound([1,2,2,5],2) ==> 1
fn lowerBound(xs, x) {
    let a = toList(xs);
    mut lo = 0;
    mut hi = len(a);
    while lo < hi {
        let mid = int((lo + hi) / 2);
        if a[mid] < x {
            (lo = mid + 1);
        } else {
            (hi = mid);
        }
    }
    return lo;
}

//> upperBound([1,2,2,5],2) ==> 3
fn upperBound(xs, x) {
    let a = toList(xs);
    mut lo = 0;
    mut hi = len(a);
    while lo < hi {
        let mid = int((lo + hi) / 2);
        if a[mid] <= x {
            (lo = mid + 1);
        } else {
            (hi = mid);
        }
    }
    return lo;
}

//> binarySearch([1,2,2,5],2) ==> Some(1)
fn binarySearch(xs, x) {
    let a = toList(xs);
    let i = lowerBound(a, x);
    if i < len(a) and a[i] == x {
        return Some(i);
    }
    return None();
}

//> equalRange([1,2,2,5],2) ==> (1,3)
fn equalRange(xs, x) {
    let a = toList(xs);
    return (lowerBound(a, x), upperBound(a, x));
}

//> insertSorted([1,4],2) ==> [1,2,4]
// sequence
fn insertSorted(xs, x) {
    let a = toList(xs);
    return insertAt(a, upperBound(a, x), x);
}

//> nthSmallest([8,3,2],1) ==> Some(3)
fn nthSmallest(xs, n) {
    return get(toList(orderBy(xs, (x) => x)), n);
}

//> nLargest([2,4,1,3],2) ==> [4,3]
// sequence
fn nLargest(xs, n) {
    return take(orderByDescending(xs, (x) => x), n);
}

//> inversionCount([3,1,2]) ==> 2
fn inversionCount(xs) {
    let a = toList(xs);
    mut n = 0;
    for i in range_iter(0, len(a)) {
        for j in range_iter(i + 1, len(a)) {
            if a[i] > a[j] {
                (n += 1);
            }
        }
    }
    return n;
}

//> nextPermutation([1,3,2]) ==> Some([2,1,3])
fn nextPermutation(xs) {
    mut a = toList(xs);
    mut i = len(a) - 2;
    while i >= 0 and a[i] >= a[i + 1] {
        (i -= 1);
    }
    if i < 0 {
        return None();
    }
    mut j = len(a) - 1;
    while a[j] <= a[i] {
        (j -= 1);
    }
    (a = toList(swapAt(a, i, j)));
    return Some(toList(concat(take(a, i + 1), toList(reverse(toList(skip(a, i + 1)))))));
}

//> permutations([2,1]) ==> [[1,2],[2,1]]
// sequence
fn permutations(xs) {
    let first = toList(orderBy(xs, (x) => x));
    fn step(prev) {
        let Some(row) = prev else {
            return Some((first, Some(first)));
        }
        let Some(next) = nextPermutation(row) else {
            return None();
        }
        return Some((next, Some(next)));
    }
    return unfold(None(), step);
}

//> combinations([1,2,3],2) ==> [[1,2],[1,3],[2,3]]
// sequence
fn combinations(xs, k) {
    assert(k >= 0 and k % 1 == 0);
    if k == 0 {
        return [[]];
    }
    if k == 1 {
        return map(xs, (x) => [x]);
    }
    let a = toList(xs);
    fn extend(i) {
        return map(combinations(skip(a, i + 1), k - 1), (rest) => toList(prepend(rest, a[i])));
    }
    return flat_map(range(0, len(a) - k + 1), extend);
}

//> combinationsWithReplacement([1,2],2) ==> [[1,1],[1,2],[2,2]]
// sequence
fn combinationsWithReplacement(xs, k) {
    assert(k >= 0 and k % 1 == 0);
    if k == 0 {
        return [[]];
    }
    if k == 1 {
        return map(xs, (x) => [x]);
    }
    let a = toList(xs);
    fn extend(i) {
        return map(combinationsWithReplacement(skip(a, i), k - 1), (rest) => toList(prepend(rest, a[i])));
    }
    return flat_map(range(0, len(a)), extend);
}

//> cartesianProduct([[1,2],[3]]) ==> [[1,3],[2,3]]
// sequence
fn cartesianProduct(axes) {
    fn extend(previous, axis) {
        return flat_map(previous, (row) => map(axis, (x) => toList(append(row, x))));
    }
    return fold(axes, [[]], extend);
}

//> rotations([1,2,3]) ==> [[1,2,3],[2,3,1],[3,1,2]]
// sequence
fn rotations(xs) {
    let a = toList(xs);
    return range(0, len(a)) | map((i) => toList(rotateLeft(a, i)));
}

//> isRotation([1,2,3],[2,3,1]) ==> true
fn isRotation(xs, ys) {
    let a = toList(xs);
    let b = toList(ys);
    if len(a) != len(b) {
        return false;
    }
    return findSlice(toList(concat(a, a)), b) != None();
}

//> longestIncreasingSubsequence([3,1,2,4]) ==> [1,2,4]
// sequence
fn longestIncreasingSubsequence(xs) {
    let a = toList(xs);
    mut paths = [];
    mut best = [];
    for i in range_iter(0, len(a)) {
        mut p = [];
        for j in range_iter(0, i) {
            if a[j] < a[i] and len(paths[j]) > len(p) {
                (p = paths[j]);
            }
        }
        (p = toList(append(p, a[i])));
        (paths = toList(concat(paths, [p])));
        if len(p) > len(best) {
            (best = p);
        }
    }
    return best;
}

//> sortSegment([9,3,1,2,8],1,4) ==> [9,1,2,3,8]
// sequence
fn sortSegment(xs, lo, hi) {
    let a = toList(xs);
    assert(hi <= len(a));
    return splice(a, lo, hi - lo, toList(orderBy(slice(a, lo, hi), (x) => x)));
}

//> bucketize([0,3,6],[2,5]) ==> [[0],[3],[6]]
// sequence
fn bucketize(xs, bounds) {
    let b = toList(bounds);
    assert(isSorted(b));
    mut out = range(0, len(b) + 1) | map((i) => []) | toList;
    for x in xs {
        let i = upperBound(b, x);
        (out[i] = toList(append(out[i], x)));
    }
    return out;
}
