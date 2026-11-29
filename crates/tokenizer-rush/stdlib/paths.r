//> boundingBox([[2,5],[-1,6],[3,0]]) ==> Some(([-1,0],[3,6]))
fn boundingBox(points) {
    let a = toList(points);
    if len(a) == 0 {
        return None();
    }
    let cols = toList(transpose(a));
    mut lo = [];
    mut hi = [];
    for c in cols {
        let Some(l) = min(c) else {
            return None();
        }
        let Some(h) = max(c) else {
            return None();
        }
        (lo = toList(concat(lo, [l])));
        (hi = toList(concat(hi, [h])));
    }
    return Some((lo, hi));
}

//> centroid([[0,2],[4,6]]) ==> [2,4]
// sequence
fn centroid(points) {
    let a = toList(points);
    assert(len(a) > 0);
    return map(columnSums(a), (s) => float(s) / len(a));
}

//> weightedCentroid([[0,2],[4,6]],[1,3]) ==> [3,5]
// sequence
fn weightedCentroid(points, weights) {
    let w = toList(weights);
    let a = toList(points);
    assert(len(a) == len(w) and len(a) > 0);
    return map(transpose(a), (col) => weightedMean(col, w));
}

//> polylineLength([[0,0],[3,4],[3,6]]) ==> 7
fn polylineLength(points) {
    return sum(pairwise(points), (p) => euclideanDistance(p[0], p[1]));
}

//> arcLengths([[0,0],[3,4],[3,6]]) ==> [0,5,7]
// sequence
fn arcLengths(points) {
    let a = toList(points);
    if len(a) == 0 {
        return [];
    }
    return prepend(toList(cumulativeSum(toList(map(pairwise(a), (p) => euclideanDistance(p[0], p[1]))))), 0);
}

//> interpolatePath([[0,0],[4,0],[4,4]],6) ==> [4,2]
// sequence
fn interpolatePath(points, distance) {
    let a = toList(dedupAdjacent(points));
    assert(len(a) > 0);
    let d = toList(arcLengths(a));
    if distance <= 0 {
        return a[0];
    }
    if distance >= d[len(d) - 1] {
        return a[len(a) - 1];
    }
    let j = upperBound(d, distance);
    let t = float(distance - d[j - 1]) / float(d[j] - d[j - 1]);
    return zipWith(a[j - 1], a[j], (x, y) => x + t * (y - x));
}

//> resamplePath([[0,0],[4,0],[4,4]],3) ==> [[0,0],[4,0],[4,4]]
// sequence
fn resamplePath(points, n) {
    let a = toList(points);
    assert(n >= 0 and n % 1 == 0);
    if n == 0 or len(a) == 0 {
        return [];
    }
    if n == 1 {
        return [a[0]];
    }
    let total = polylineLength(a);
    return map(range(0, n), (i) => toList(interpolatePath(a, total * i / (n - 1))));
}

//> closeRing([[0,0],[1,0],[1,1]]) ==> [[0,0],[1,0],[1,1],[0,0]]
// sequence
fn closeRing(points) {
    let a = toList(points);
    if len(a) == 0 or a[0] == a[len(a) - 1] {
        return a;
    }
    return append(a, a[0]);
}

//> signedArea([[0,0],[2,0],[0,2]]) ==> 2
fn signedArea(points) {
    return float(sum(pairwise(closeRing(points)), (p) => p[0][0] * p[1][1] - p[1][0] * p[0][1])) / 2;
}

//> polygonCentroid([[0,0],[3,0],[0,3]]) ==> [1,1]
// sequence
fn polygonCentroid(points) {
    let a = toList(closeRing(points));
    let area = signedArea(a);
    assert(area != 0);
    mut x = 0;
    mut y = 0;
    for p in pairwise(a) {
        let c = p[0][0] * p[1][1] - p[1][0] * p[0][1];
        (x += (p[0][0] + p[1][0]) * c);
        (y += (p[0][1] + p[1][1]) * c);
    }
    return [float(x) / (6 * area), float(y) / (6 * area)];
}

//> pointInPolygon([[0,0],[4,0],[4,4],[0,4]],[2,2]) ==> true
fn pointInPolygon(points, q) {
    mut inside = false;
    for p in pairwise(closeRing(points)) {
        let a = p[0];
        let b = p[1];
        let cross = (q[0] - a[0]) * (b[1] - a[1]) - (q[1] - a[1]) * (b[0] - a[0]);
        if cross == 0 and (q[0] - a[0]) * (q[0] - b[0]) <= 0 and (q[1] - a[1]) * (q[1] - b[1]) <= 0 {
            return true;
        }
        if a[1] > q[1] != (b[1] > q[1]) and q[0] < a[0] + float((b[0] - a[0]) * (q[1] - a[1])) / float(b[1] - a[1]) {
            (inside = ! inside);
        }
    }
    return inside;
}

//> convexHull([[1,1],[0,0],[2,0],[0,2]]) ==> [[0,0],[2,0],[0,2]]
// sequence
fn convexHull(points) {
    let a = toList(orderBy(distinct(toList(points)), (p) => (p[0], p[1])));
    if len(a) < 2 {
        return a;
    }
    mut hull = [];
    for seq in [a, toList(reverse(a))] {
        mut chain = [];
        for p in seq {
            while len(chain) >= 2 {
                let u = chain[len(chain) - 2];
                let v = chain[len(chain) - 1];
                if (v[0] - u[0]) * (p[1] - u[1]) - (v[1] - u[1]) * (p[0] - u[0]) > 0 {
                    break;
                }
                (chain = toList(skipLast(chain, 1)));
            }
            (chain = toList(concat(chain, [p])));
        }
        (hull = toList(concat(hull, toList(skipLast(chain, 1)))));
    }
    return hull;
}

//> closestPair([[0,0],[5,0],[6,0]]) ==> Some(([5,0],[6,0]))
fn closestPair(points) {
    let a = toList(points);
    mut out = None();
    mut best = 0;
    for i in range_iter(0, len(a)) {
        for j in range_iter(i + 1, len(a)) {
            let d = euclideanDistance(a[i], a[j]);
            if out == None() or d < best {
                (best = d);
                (out = Some((a[i], a[j])));
            }
        }
    }
    return out;
}

//> projectToSegment([[0,0],[4,0]],[2,3]) ==> [2,0]
// sequence
fn projectToSegment(segment, q) {
    let a = segment[0];
    let b = segment[1];
    let v = toList(residuals(b, a));
    let d = sumSquares(v);
    if d == 0 {
        return a;
    }
    let t = clamp(float(innerProduct(toList(residuals(q, a)), v)) / float(d), 0, 1);
    return zipWith(a, v, (x, y) => x + t * y);
}

//> nearestPointOnPath([[0,0],[4,0],[4,4]],[3,2]) ==> Some([4,2])
fn nearestPointOnPath(points, q) {
    let a = toList(points);
    if len(a) == 1 {
        return Some(a[0]);
    }
    return minBy(toList(map(pairwise(a), (p) => toList(projectToSegment(p, q)))), (v) => euclideanDistance(v, q));
}

//> simplifyPath([[0,0],[1,0],[2,0]],0) ==> [[0,0],[2,0]]
// sequence
fn simplifyPath(points, tolerance) {
    assert(tolerance >= 0);
    let a = toList(points);
    if len(a) <= 2 {
        return a;
    }
    let ends = [a[0], a[len(a) - 1]];
    mut k = 0;
    mut best = 0;
    for i in range_iter(1, len(a) - 1) {
        let d = euclideanDistance(a[i], toList(projectToSegment(ends, a[i])));
        if d > best {
            (best = d);
            (k = i);
        }
    }
    if best <= tolerance {
        return ends;
    }
    return toList(concat(skipLast(toList(simplifyPath(toList(take(a, k + 1)), tolerance)), 1), toList(simplifyPath(toList(skip(a, k)), tolerance))));
}

//> bezierPoint([[0,0],[2,4],[4,0]],0.5) ==> [2,2]
// sequence
fn bezierPoint(points, t) {
    mut a = toList(points);
    assert(len(a) > 0);
    matrixShape(a);
    while len(a) > 1 {
        (a = toList(map(pairwise(a), (p) => toList(zipWith(p[0], p[1], (x, y) => (1 - t) * x + t * y)))));
    }
    return a[0];
}

//> splitBezier([[0,0],[4,0]],0.5) ==> ([[0,0],[2,0]],[[2,0],[4,0]])
fn splitBezier(points, t) {
    mut a = toList(points);
    assert(len(a) > 0);
    matrixShape(a);
    mut l = [];
    mut r = [];
    while len(a) > 0 {
        (l = toList(concat(l, [a[0]])));
        (r = toList(concat(r, [a[len(a) - 1]])));
        (a = toList(map(pairwise(a), (p) => toList(zipWith(p[0], p[1], (x, y) => x + t * (y - x))))));
    }
    return (l, toList(reverse(r)));
}

//> chaikin([[0,0],[4,0]]) ==> [[0,0],[1,0],[3,0],[4,0]]
// sequence
fn chaikin(points) {
    let a = toList(points);
    if len(a) < 2 {
        return a;
    }
    mut out = [a[0]];
    for p in pairwise(a) {
        (out = toList(concat(out, [toList(zipWith(p[0], p[1], (x, y) => 0.75 * x + 0.25 * y)), toList(zipWith(p[0], p[1], (x, y) => 0.25 * x + 0.75 * y))])));
    }
    return append(out, a[len(a) - 1]);
}

//> translatePoints([[0,1],[2,3]],[4,-1]) ==> [[4,0],[6,2]]
// sequence
fn translatePoints(points, delta) {
    let d = toList(delta);
    return map(toList(points), (p) => toList(residuals(p, toList(map(d, (x) => - x)))));
}

//> transformPoints([[1,2]],[[0,-1],[1,0]],[3,0]) ==> [[1,1]]
// sequence
fn transformPoints(points, matrix, offset) {
    return translatePoints(toList(map(toList(points), (p) => toList(matvec(matrix, p)))), offset);
}

//> centerPoints([[0,0],[4,2]]) ==> [[-2,-1],[2,1]]
// sequence
fn centerPoints(points) {
    let a = toList(points);
    let c = toList(centroid(a));
    return map(a, (p) => toList(residuals(p, c)));
}

//> turningCosines([[0,0],[1,0],[1,1]]) ==> [0]
// sequence
fn turningCosines(points) {
    let a = toList(points);
    return map(toList(window(a, 3)), (w) => cosineSimilarity(toList(residuals(w[1], w[0])), toList(residuals(w[2], w[1]))));
}

//> taxicabPath([[0,0],[3,4],[2,5]]) ==> 9
fn taxicabPath(points) {
    return sum(pairwise(points), (p) => manhattanDistance(p[0], p[1]));
}

//> voxelGroups([[0,1],[1,0],[3,0]],2) ==> [([0,0],[[0,1],[1,0]]),([1,0],[[3,0]])]
// sequence
fn voxelGroups(points, size) {
    assert(size > 0);
    return groupPairs(points, (p) => toList(map(p, (x) => if float(x) / float(size) < int(x / size) { int(x / size) - 1 } else { int(x / size) })));
}
