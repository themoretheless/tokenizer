//> mergeIntervals([(1,4),(2,6),(9,10)]) ==> [(1,6),(9,10)]
// sequence
fn mergeIntervals(xs) {
    let a = toList(orderBy(xs, (p) => p[0]));
    mut out = [];
    for p in a {
        assert(p[0] <= p[1]);
        if p[0] < p[1] {
            let n = len(out);
            if n == 0 or out[n - 1][1] < p[0] {
                (out = toList(concat(out, [(p[0], p[1])])));
            } else {
                let prev = out[n - 1];
                if p[1] > prev[1] {
                    (out[n - 1] = (prev[0], p[1]));
                }
            }
        }
    }
    return out;
}

//> intervalIntersection([(1,4),(6,9)],[(2,7)]) ==> [(2,4),(6,7)]
// sequence
fn intervalIntersection(xs, ys) {
    let a = toList(mergeIntervals(xs));
    let b = toList(mergeIntervals(ys));
    mut out = [];
    mut i = 0;
    mut j = 0;
    while i < len(a) and j < len(b) {
        let l = if a[i][0] > b[j][0] { a[i][0] } else { b[j][0] };
        let h = if a[i][1] < b[j][1] { a[i][1] } else { b[j][1] };
        if l < h {
            (out = toList(concat(out, [(l, h)])));
        }
        if a[i][1] < b[j][1] {
            (i += 1);
        } else {
            (j += 1);
        }
    }
    return out;
}

//> intervalDifference([(1,8)],[(2,3),(5,7)]) ==> [(1,2),(3,5),(7,8)]
// sequence
fn intervalDifference(xs, ys) {
    let a = toList(mergeIntervals(xs));
    let b = toList(mergeIntervals(ys));
    mut out = [];
    for p in a {
        mut start = p[0];
        for q in b {
            if q[0] >= p[1] {
                break;
            }
            if q[1] > start {
                if q[0] > start {
                    (out = toList(concat(out, [(start, q[0])])));
                }
                (start = q[1]);
            }
        }
        if start < p[1] {
            (out = toList(concat(out, [(start, p[1])])));
        }
    }
    return out;
}

//> intervalGaps([(1,3),(6,8),(9,10)]) ==> [(3,6),(8,9)]
// sequence
fn intervalGaps(xs) {
    return map(pairwise(mergeIntervals(xs)), (p) => (p[0][1], p[1][0]));
}

//> coveredLength([(1,4),(2,6)]) ==> 5
fn coveredLength(xs) {
    return sum(mergeIntervals(xs), (p) => p[1] - p[0]);
}

//> intervalHull([(3,5),(1,2)]) ==> Some((1,5))
fn intervalHull(xs) {
    let a = toList(mergeIntervals(xs));
    if len(a) == 0 {
        return None();
    }
    return Some((a[0][0], a[len(a) - 1][1]));
}

//> intervalEvents([(0,2),(1,3)]) ==> [(0,1),(1,1),(2,-1),(3,-1)]
// sequence
fn intervalEvents(xs) {
    mut events = [];
    for p in xs {
        assert(p[0] <= p[1]);
        if p[0] < p[1] {
            (events = toList(concat(events, [(p[0], 1), (p[1], - 1)])));
        }
    }
    let groups = toList(groupPairs(events, (p) => p[0]));
    return orderBy(map(groups, (g) => (g[0], sum(g[1], (p) => p[1]))), (p) => p[0]);
}

//> coverageSegments([(0,2),(1,3)]) ==> [(0,1,1),(1,2,2),(2,3,1)]
// sequence
fn coverageSegments(xs) {
    let ev = toList(intervalEvents(xs));
    mut depth = 0;
    fn emit(i) {
        mut out = [];
        (depth += ev[i][1]);
        if depth > 0 {
            (out = toList(concat(out, [(ev[i][0], ev[i + 1][0], depth)])));
        }
        return out;
    }
    return flat_map(range_iter(0, len(ev) - 1), emit);
}

//> peakConcurrency([(0,3),(1,2),(1,4)]) ==> 3
fn peakConcurrency(xs) {
    let Some(p) = maxBy(toList(coverageSegments(xs)), (p) => p[2]) else {
        return 0;
    }
    return p[2];
}

//> intervalDepthAt([(0,2),(1,3)],2) ==> 1
fn intervalDepthAt(xs, x) {
    return count(xs, (p) => p[0] <= x and x < p[1]);
}

//> clipIntervals([(-2,3),(1,9)],0,5) ==> [(0,3),(1,5)]
// sequence
fn clipIntervals(xs, lo, hi) {
    assert(lo <= hi);
    fn emit(p) {
        mut out = [];
        assert(p[0] <= p[1]);
        let l = if p[0] < lo { lo } else { p[0] };
        let h = if p[1] > hi { hi } else { p[1] };
        if l < h {
            (out = toList(concat(out, [(l, h)])));
        }
        return out;
    }
    return flat_map(xs, emit);
}

//> intervalJoin([(0,3),(4,6)],[(2,4),(5,7)]) ==> [((0,3),(2,4)),((4,6),(5,7))]
// sequence
fn intervalJoin(xs, ys) {
    let b = toList(ys);
    fn emit(p) {
        mut out = [];
        for q in b {
            if p[0] < p[1] and q[0] < q[1] and p[0] < q[1] and q[0] < p[1] {
                (out = toList(concat(out, [(p, q)])));
            }
        }
        return out;
    }
    return flat_map(xs, emit);
}

//> intervalSchedule([(0,4),(1,2),(2,3),(3,6)]) ==> [(1,2),(2,3),(3,6)]
// sequence
fn intervalSchedule(xs) {
    let a = toList(orderBy(xs, (p) => p[1]));
    mut out = [];
    for p in a {
        assert(p[0] < p[1]);
        if len(out) == 0 or p[0] >= out[len(out) - 1][1] {
            (out = toList(concat(out, [p])));
        }
    }
    return out;
}

//> assignLanes([(0,3),(1,2),(2,4)]) ==> [0,1,1]
// sequence
fn assignLanes(xs) {
    let a = toList(xs);
    let indices = toList(argsort(toList(map(a, (p) => p[0]))));
    mut lanes = [];
    mut out = toList(tile([0], len(a)));
    for i in indices {
        let p = a[i];
        assert(p[0] < p[1]);
        mut j = 0;
        while j < len(lanes) and lanes[j] > p[0] {
            (j += 1);
        }
        if j == len(lanes) {
            (lanes = toList(concat(lanes, [p[1]])));
        } else {
            (lanes[j] = p[1]);
        }
        (out[i] = j);
    }
    return out;
}

//> weightedIntervalSchedule([(0,3,4),(0,1,3),(1,3,3)]) ==> [(0,1,3),(1,3,3)]
// sequence
fn weightedIntervalSchedule(xs) {
    let a = toList(orderBy(xs, (p) => p[1]));
    mut score = [0];
    mut paths = [[]];
    for i in range_iter(0, len(a)) {
        let p = a[i];
        assert(p[0] < p[1]);
        let ends = toList(map(take(a, i), (q) => q[1]));
        let k = upperBound(ends, p[0]);
        let alt = score[k] + p[2];
        if alt > score[i] {
            (score = toList(concat(score, [alt])));
            (paths = toList(concat(paths, [toList(append(paths[k], p))])));
        } else {
            (score = toList(concat(score, [score[i]])));
            (paths = toList(concat(paths, [paths[i]])));
        }
    }
    return paths[len(a)];
}

//> integerRuns([5,2,1,4,4]) ==> [(1,3),(4,6)]
// sequence
fn integerRuns(xs) {
    let a = toList(orderBy(distinct(toList(xs)), (x) => x));
    assert(all(a, (x) => x % 1 == 0));
    return mergeIntervals(toList(map(a, (x) => (x, x + 1))));
}

//> expandIntervals([(1,3),(4,6)]) ==> [1,2,4,5]
// sequence
fn expandIntervals(xs) {
    fn emit(p) {
        mut out = [];
        assert(p[0] % 1 == 0 and p[1] % 1 == 0 and p[0] <= p[1]);
        (out = toList(concat(out, toList(range(p[0], p[1])))));
        return out;
    }
    return flat_map(xs, emit);
}

//> maskToIntervals([false,true,true,false,true]) ==> [(1,3),(4,5)]
// sequence
fn maskToIntervals(mask) {
    let indices = toList(map(filter(enumerate(mask), (p) => p[1]), (p) => p[0]));
    return integerRuns(indices);
}

//> intervalsToMask([(1,3),(4,5)],5) ==> [false,true,true,false,true]
// sequence
fn intervalsToMask(xs, n) {
    mut out = toList(tile([false], n));
    for p in mergeIntervals(xs) {
        assert(p[0] >= 0 and p[1] <= n and p[0] % 1 == 0 and p[1] % 1 == 0);
        for i in range_iter(p[0], p[1]) {
            (out[i] = true);
        }
    }
    return out;
}

//> intervalOffsets([2,0,3]) ==> [(0,2),(2,2),(2,5)]
// sequence
fn intervalOffsets(lengths) {
    mut offset = 0;
    fn emit(n) {
        mut out = [];
        assert(n >= 0 and n % 1 == 0);
        (out = toList(concat(out, [(offset, offset + n)])));
        (offset += n);
        return out;
    }
    return flat_map(lengths, emit);
}

//> splitByLengths([1,2,3],[2,0,1]) ==> [[1,2],[],[3]]
// sequence
fn splitByLengths(xs, lengths) {
    let a = toList(xs);
    let b = toList(lengths);
    assert(sum(b) == len(a));
    return map(intervalOffsets(b), (p) => toList(slice(a, p[0], p[1])));
}

//> partitionByWeight([2,3,4,1],5,x=>x) ==> [[2,3],[4,1]]
// sequence
fn partitionByWeight(xs, capacity, weight) {
    assert(capacity >= 0);
    mut out = [];
    mut row = [];
    mut load = 0;
    for x in xs {
        let w = weight(x);
        assert(w >= 0 and w <= capacity);
        if len(row) > 0 and load + w > capacity {
            (out = toList(concat(out, [row])));
            (row = []);
            (load = 0);
        }
        (row = toList(concat(row, [x])));
        (load += w);
    }
    if len(row) > 0 {
        (out = toList(concat(out, [row])));
    }
    return out;
}

//> firstFitBins([4,3,2,1],5) ==> [[4,1],[3,2]]
// sequence
fn firstFitBins(xs, capacity) {
    assert(capacity >= 0);
    mut bins = [];
    for x in xs {
        assert(x >= 0 and x <= capacity);
        mut i = 0;
        while i < len(bins) and sum(bins[i]) + x > capacity {
            (i += 1);
        }
        if i == len(bins) {
            (bins = toList(concat(bins, [[x]])));
        } else {
            (bins[i] = toList(append(bins[i], x)));
        }
    }
    return bins;
}
