//> euclideanDistance([1,2],[4,6]) ==> 5
fn euclideanDistance(xs, ys) {
    return sqrt(sumSquares(toList(residuals(xs, ys))));
}

//> manhattanDistance([1,2],[4,6]) ==> 7
fn manhattanDistance(xs, ys) {
    return sumAbsolute(toList(residuals(xs, ys)));
}

//> chebyshevDistance([1,2],[4,6]) ==> 4
fn chebyshevDistance(xs, ys) {
    mut m = 0;
    for d in residuals(xs, ys) {
        let v = if d >= 0 { d } else { - d };
        if v > m {
            (m = v);
        }
    }
    return m;
}

//> minkowskiDistance([0,0],[3,4],2) ==> 5
fn minkowskiDistance(xs, ys, p) {
    assert(p >= 1);
    let d = toList(residuals(xs, ys));
    return sum(d, (x) => (if x >= 0 { x } else { - x }) ** p) ** (1.0 / float(p));
}

//> canberraDistance([0,1],[0,3]) ==> 0.5
fn canberraDistance(xs, ys) {
    let a = toList(xs);
    let b = toList(ys);
    assert(len(a) == len(b));
    mut s = 0;
    for i in range_iter(0, len(a)) {
        let denom = sumAbsolute([a[i], b[i]]);
        if denom > 0 {
            (s += sumAbsolute([a[i] - b[i]]) / denom);
        }
    }
    return s;
}

//> brayCurtis([1,2],[2,1]) ==> 0.3333333333333333
fn brayCurtis(xs, ys) {
    let a = toList(xs);
    let b = toList(ys);
    let den = sumAbsolute(toList(zipWith(a, b, (x, y) => x + y)));
    assert(den > 0);
    return manhattanDistance(a, b) / den;
}

//> cosineSimilarity([1,0],[0,1]) ==> 0
fn cosineSimilarity(xs, ys) {
    let a = toList(xs);
    let b = toList(ys);
    return innerProduct(a, b) / sqrt(sumSquares(a) * sumSquares(b));
}

//> hammingDistance(['a','b'],['b','b']) ==> 1
fn hammingDistance(xs, ys) {
    let a = toList(xs);
    let b = toList(ys);
    assert(len(a) == len(b));
    return count(zip(a, b), (p) => p[0] != p[1]);
}

//> editDistance(['a','b','c'],['b','d']) ==> 2
fn editDistance(xs, ys) {
    let b = toList(ys);
    mut prev = toList(range(0, len(b) + 1));
    for x in xs {
        mut row = [prev[0] + 1];
        for j in range_iter(0, len(b)) {
            let cost = if x == b[j] { 0 } else { 1 };
            let Some(m) = min([prev[j] + cost, prev[j + 1] + 1, row[j] + 1]) else {
                return 0;
            }
            (row = toList(concat(row, [m])));
        }
        (prev = row);
    }
    return prev[len(b)];
}

//> longestCommonSubsequence([1,2,3,4],[2,4]) ==> [2,4]
// sequence
fn longestCommonSubsequence(xs, ys) {
    let b = toList(ys);
    mut prev = toList(tile([[]], len(b) + 1));
    for x in xs {
        mut row = [[]];
        for j in range_iter(0, len(b)) {
            if x == b[j] {
                (row = toList(concat(row, [toList(append(prev[j], x))])));
            } else {
                (row = toList(concat(row, [if len(prev[j + 1]) >= len(row[j]) { prev[j + 1] } else { row[j] }])));
            }
        }
        (prev = row);
    }
    return prev[len(b)];
}

//> longestCommonSlice([0,1,2,3],[1,2,8]) ==> [1,2]
// sequence
fn longestCommonSlice(xs, ys) {
    let a = toList(xs);
    let b = toList(ys);
    mut prev = toList(tile([0], len(b) + 1));
    mut end = 0;
    mut best = 0;
    for i in range_iter(0, len(a)) {
        mut row = [0];
        for j in range_iter(0, len(b)) {
            let n = if a[i] == b[j] { prev[j] + 1 } else { 0 };
            (row = toList(concat(row, [n])));
            if n > best {
                (best = n);
                (end = i + 1);
            }
        }
        (prev = row);
    }
    return slice(a, end - best, end);
}

//> dynamicTimeWarping([1,2,2],[1,2]) ==> 0
fn dynamicTimeWarping(xs, ys) {
    let a = toList(xs);
    let b = toList(ys);
    if len(a) == 0 and len(b) == 0 {
        return 0;
    }
    assert(len(a) > 0 and len(b) > 0);
    mut prev = [];
    for i in range_iter(0, len(a)) {
        mut row = [];
        for j in range_iter(0, len(b)) {
            mut options = [];
            if i > 0 {
                (options = toList(concat(options, [prev[j]])));
            }
            if j > 0 {
                (options = toList(concat(options, [row[j - 1]])));
            }
            if i > 0 and j > 0 {
                (options = toList(concat(options, [prev[j - 1]])));
            }
            let m = match min(options) {
                Some(v) => v,
                None => 0,
            };
            (row = toList(concat(row, [m + sumAbsolute([a[i] - b[j]])])));
        }
        (prev = row);
    }
    return prev[len(b) - 1];
}

//> nearestNeighbors([[0],[4],[2]],[3],2) ==> [[4],[2]]
// sequence
fn nearestNeighbors(points, query, n) {
    return take(orderBy(points, (p) => euclideanDistance(p, query)), n);
}

//> distanceMatrix([[0],[2]],euclideanDistance) ==> [[0,2],[2,0]]
// sequence
fn distanceMatrix(points, metric) {
    let a = toList(points);
    return map(a, (x) => toList(map(a, (y) => metric(x, y))));
}

//> hausdorffDistance([[0],[2]],[[1]]) ==> 1
fn hausdorffDistance(xs, ys) {
    let a = toList(xs);
    let b = toList(ys);
    assert(len(a) > 0 and len(b) > 0);
    let ab = toList(map(a, (x) => euclideanDistance(x, toList(nearestNeighbors(b, x, 1))[0])));
    let ba = toList(map(b, (y) => euclideanDistance(y, toList(nearestNeighbors(a, y, 1))[0])));
    let Some(m) = max(toList(concat(ab, ba))) else {
        return 0;
    }
    return m;
}

//> earthMover1d([1,0,0],[0,0,1]) ==> 2
fn earthMover1d(xs, ys) {
    let a = toList(xs);
    let b = toList(ys);
    assert(all(a, (x) => x >= 0) and all(b, (x) => x >= 0) and sum(a) == sum(b));
    return sumAbsolute(toList(cumulativeSum(toList(residuals(a, b)))));
}

//> hellingerDistance([1,0],[0,1]) ==> 1
fn hellingerDistance(xs, ys) {
    let a = toList(map(normalizeWeights(xs), sqrt));
    let b = toList(map(normalizeWeights(ys), sqrt));
    return sqrt(sumSquares(toList(residuals(a, b))) / 2);
}

//> bhattacharyyaCoefficient([1,0],[0,1]) ==> 0
fn bhattacharyyaCoefficient(xs, ys) {
    let a = toList(normalizeWeights(xs));
    let b = toList(normalizeWeights(ys));
    assert(len(a) == len(b));
    return sum(zipWith(a, b, (p, q) => sqrt(p * q)));
}

//> variationDistance([1,0],[0,1]) ==> 1
fn variationDistance(xs, ys) {
    return manhattanDistance(toList(normalizeWeights(xs)), toList(normalizeWeights(ys))) / 2;
}

//> confusionMatrix(['a','b','a'],['b','b','a'],['a','b']) ==> [[1,1],[0,1]]
// sequence
fn confusionMatrix(actual, predicted, labels) {
    let a = toList(actual);
    let b = toList(predicted);
    let ks = toList(labels);
    assert(len(a) == len(b));
    return adjacencyMatrix(toList(zip(a, b)), ks);
}

//> accuracy([1,1,0,0],[1,0,0,0]) ==> 0.75
fn accuracy(actual, predicted) {
    let a = toList(actual);
    assert(len(a) > 0);
    return 1 - hammingDistance(a, predicted) / len(a);
}

//> binaryCounts([1,1,0,0],[1,0,1,0],1) ==> (1,1,1,1)
fn binaryCounts(actual, predicted, pos) {
    let a = toList(actual);
    let b = toList(predicted);
    assert(len(a) == len(b));
    mut tp = 0;
    mut fp = 0;
    mut fnn = 0;
    mut tn = 0;
    for p in zip(a, b) {
        if p[0] == pos {
            if p[1] == pos {
                (tp += 1);
            } else {
                (fnn += 1);
            }
        } else {
            if p[1] == pos {
                (fp += 1);
            } else {
                (tn += 1);
            }
        }
    }
    return (tp, fp, fnn, tn);
}

//> precisionScore([1,0,1],[1,1,0],1) ==> 0.5
fn precisionScore(actual, predicted, pos) {
    let c = binaryCounts(actual, predicted, pos);
    return c[0] / (c[0] + c[1]);
}

//> recallScore([1,1,0],[1,0,0],1) ==> 0.5
fn recallScore(actual, predicted, pos) {
    let c = binaryCounts(actual, predicted, pos);
    return c[0] / (c[0] + c[2]);
}

//> specificityScore([1,0,0],[1,1,0],1) ==> 0.5
fn specificityScore(actual, predicted, pos) {
    let c = binaryCounts(actual, predicted, pos);
    return c[3] / (c[3] + c[1]);
}

//> fBetaScore([1,1,0],[1,0,1],1,1) ==> 0.5
fn fBetaScore(actual, predicted, pos, beta) {
    assert(beta > 0);
    let c = binaryCounts(actual, predicted, pos);
    let w = beta * beta;
    return (1 + w) * c[0] / ((1 + w) * c[0] + w * c[2] + c[1]);
}

//> matthewsCorrelation([1,0,1,0],[1,0,1,0],1) ==> 1
fn matthewsCorrelation(actual, predicted, pos) {
    let (t, p, n, z) = binaryCounts(actual, predicted, pos);
    return (t * z - p * n) / sqrt((t + p) * (t + n) * (z + p) * (z + n));
}

//> balancedAccuracy([1,1,0,0],[1,0,0,0],1) ==> 0.75
fn balancedAccuracy(actual, predicted, pos) {
    let c = binaryCounts(actual, predicted, pos);
    return (c[0] / (c[0] + c[2]) + c[3] / (c[3] + c[1])) / 2;
}

//> rocAuc([1,0,1],[3,1,2],1) ==> 1
fn rocAuc(actual, scores, pos) {
    let a = toList(actual);
    let b = toList(scores);
    assert(len(a) == len(b));
    let positives = toList(map(filter(zip(a, b), (p) => p[0] == pos), (p) => p[1]));
    let negatives = toList(map(filter(zip(a, b), (p) => p[0] != pos), (p) => p[1]));
    mut wins = 0;
    for x in positives {
        for y in negatives {
            if x > y {
                (wins += 1);
            } else {
                if x == y {
                    (wins += 0.5);
                }
            }
        }
    }
    return wins / (len(positives) * len(negatives));
}

//> averagePrecision([1,0,1],[3,1,2],1) ==> 1
fn averagePrecision(actual, scores, pos) {
    let a = toList(actual);
    let b = toList(scores);
    assert(len(a) == len(b));
    let groups = toList(groupAdjacent(toList(orderByDescending(toList(zip(a, b)), (p) => p[1])), (p) => p[1]));
    mut hits = 0;
    mut seen = 0;
    mut total = 0;
    for g in groups {
        let k = count(g, (p) => p[0] == pos);
        (hits += k);
        (seen += len(g));
        (total += k * hits / seen);
    }
    return total / hits;
}

//> brierScore([1,0],[0.5,0.5],1) ==> 0.25
fn brierScore(actual, probabilities, pos) {
    let p = toList(probabilities);
    assert(all(p, (x) => 0 <= x and x <= 1));
    return meanSquaredError(toList(map(toList(actual), (x) => if x == pos { 1 } else { 0 })), p);
}
