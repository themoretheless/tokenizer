//> product([1,2,3,4]) ==> 24
fn product(xs) {
    return fold(xs, 1, (a, x) => a * x);
}

//> sumSquares([3,4]) ==> 25
fn sumSquares(xs) {
    return sum(xs, (x) => x * x);
}

//> sumAbsolute([-1,2,-3]) ==> 6
fn sumAbsolute(xs) {
    return sum(xs, (x) => if x < 0 { - x } else { x });
}

//> spread([1,9,4]) ==> 8
fn spread(xs) {
    let a = toList(orderBy(xs, (x) => x));
    assert(len(a) > 0);
    return a[len(a) - 1] - a[0];
}

//> midrange([1,2,9]) ==> 5
fn midrange(xs) {
    let a = toList(orderBy(xs, (x) => x));
    assert(len(a) > 0);
    return a[0] / 2 + a[len(a) - 1] / 2;
}

//> quantile([1,3,7,9],0.5) ==> 5
fn quantile(xs, p) {
    let a = toList(orderBy(xs, (x) => x));
    assert(len(a) > 0 and p >= 0 and p <= 1);
    let t = (len(a) - 1) * p;
    let j = int(t);
    if j + 1 == len(a) {
        return a[j];
    }
    return a[j] + (a[j + 1] - a[j]) * (t - float(j));
}

//> quartiles([0,2,4,6,8]) ==> (2,4,6)
fn quartiles(xs) {
    let a = toList(xs);
    return (quantile(a, 0.25), quantile(a, 0.5), quantile(a, 0.75));
}

//> interquartileRange([0,2,4,6,8]) ==> 4
fn interquartileRange(xs) {
    let q = quartiles(xs);
    return q[2] - q[0];
}

//> fiveNumberSummary([0,2,4,6,8]) ==> (0,2,4,6,8)
fn fiveNumberSummary(xs) {
    let a = toList(orderBy(xs, (x) => x));
    let q = quartiles(a);
    return (a[0], q[0], q[1], q[2], a[len(a) - 1]);
}

//> percentileRank([1,2,2,3],2) ==> 0.5
fn percentileRank(xs, x) {
    let a = toList(xs);
    assert(len(a) > 0);
    return (count(a, (v) => v < x) + 0.5 * occurrences(a, x)) / len(a);
}

//> empiricalCdf([1,1,2,4]) ==> [(1,0.5),(2,0.75),(4,1)]
// sequence
fn empiricalCdf(xs) {
    let a = toList(orderBy(xs, (x) => x));
    mut total = 0;
    fn emit(p) {
        (total += p[1]);
        return (p[0], total / len(a));
    }
    return map(runLengths(a), emit);
}

//> weightedMean([2,6],[1,3]) ==> 5
fn weightedMean(xs, weights) {
    let a = toList(xs);
    let w = toList(weights);
    assert(len(a) == len(w) and all(w, (x) => x >= 0) and sum(w) > 0);
    return sum(zipWith(a, w, (x, y) => x * y)) / sum(w);
}

//> weightedQuantile([2,7],[1,3],0.5) ==> 7
fn weightedQuantile(xs, weights, p) {
    let a = toList(xs);
    let w = toList(weights);
    assert(len(a) == len(w) and all(w, (x) => x >= 0) and sum(w) > 0 and p >= 0 and p <= 1);
    let pairs = toList(orderBy(zip(a, w), (v) => v[0]));
    let target = p * sum(w);
    mut s = 0;
    for pair in pairs {
        (s += pair[1]);
        if pair[1] > 0 and s >= target {
            return pair[0];
        }
    }
    return pairs[len(pairs) - 1][0];
}

//> harmonicMean([2,6]) ==> 3
fn harmonicMean(xs) {
    let a = toList(xs);
    assert(len(a) > 0 and all(a, (x) => x > 0));
    return len(a) / sum(a, (x) => 1 / x);
}

//> quadraticMean([3,3]) ==> 3
fn quadraticMean(xs) {
    let a = toList(xs);
    assert(len(a) > 0);
    return sqrt(sumSquares(a) / len(a));
}

//> contraharmonicMean([1,3]) ==> 2.5
fn contraharmonicMean(xs) {
    let a = toList(xs);
    return sumSquares(a) / sum(a);
}

//> powerMean([1,3],1) ==> 2
fn powerMean(xs, p) {
    let a = toList(xs);
    assert(len(a) > 0 and p != 0 and all(a, (x) => x > 0));
    return (sum(a, (x) => x ** p) / len(a)) ** (1 / p);
}

//> trimmedMean([1,2,4,100],1) ==> 3
fn trimmedMean(xs, k) {
    let a = toList(orderBy(xs, (x) => x));
    assert(k >= 0 and k % 1 == 0 and 2 * k < len(a));
    return sum(slice(a, k, len(a) - k)) / (len(a) - 2 * k);
}

//> winsorize([0,2,4,6,8],0.25) ==> [2,2,4,6,6]
// sequence
fn winsorize(xs, p) {
    let a = toList(xs);
    assert(p >= 0 and p <= 0.5);
    let lo = quantile(a, p);
    let hi = quantile(a, 1 - p);
    return map(a, (x) => clamp(x, lo, hi));
}

//> centralMoment([1,3],2) ==> 1
fn centralMoment(xs, p) {
    let a = toList(xs);
    assert(len(a) > 0 and p >= 0 and p % 1 == 0);
    let m = sum(a) / len(a);
    return sum(a, (x) => (x - m) ** p) / len(a);
}

//> rawMoment([1,3],2) ==> 5
fn rawMoment(xs, p) {
    let a = toList(xs);
    assert(len(a) > 0 and p >= 0 and p % 1 == 0);
    return sum(a, (x) => x ** p) / len(a);
}

//> variance([1,3]) ==> 1
fn variance(xs) {
    mut n = 0;
    mut m = 0;
    mut s = 0;
    for x in xs {
        (n += 1);
        let d = x - m;
        (m += d / n);
        (s += d * (x - m));
    }
    assert(n > 0);
    return s / n;
}

//> sampleVariance([1,3]) ==> 2
fn sampleVariance(xs) {
    let a = toList(xs);
    assert(len(a) > 1);
    return variance(a) * len(a) / (len(a) - 1);
}

//> standardDeviation([1,3]) ==> 1
fn standardDeviation(xs) {
    return sqrt(variance(xs));
}

//> standardError([1,3]) ==> 1
fn standardError(xs) {
    let a = toList(xs);
    return sqrt(sampleVariance(a) / len(a));
}

//> coefficientOfVariation([1,3]) ==> 0.5
fn coefficientOfVariation(xs) {
    let a = toList(xs);
    return standardDeviation(a) / (sum(a) / len(a));
}

//> skewness([1,2,3]) ==> 0
fn skewness(xs) {
    let a = toList(xs);
    return centralMoment(a, 3) / standardDeviation(a) ** 3;
}

//> excessKurtosis([1,3]) ==> -2
fn excessKurtosis(xs) {
    let a = toList(xs);
    return centralMoment(a, 4) / variance(a) ** 2 - 3;
}

//> medianAbsoluteDeviation([1,2,3]) ==> 1
fn medianAbsoluteDeviation(xs) {
    let a = toList(xs);
    let m = quantile(a, 0.5);
    return quantile(toList(map(a, (x) => if x >= m { x - m } else { m - x })), 0.5);
}

//> meanAbsoluteDeviation([1,3]) ==> 1
fn meanAbsoluteDeviation(xs) {
    let a = toList(xs);
    assert(len(a) > 0);
    let m = sum(a) / len(a);
    return sum(a, (x) => if x >= m { x - m } else { m - x }) / len(a);
}

//> tukeyFences([0,1,2,3,4],1.5) ==> (-2,6)
fn tukeyFences(xs, k) {
    assert(k >= 0);
    let q = quartiles(xs);
    let d = k * (q[2] - q[0]);
    return (q[0] - d, q[2] + d);
}

//> outlierIndices([1,2,2,3,99],1.5) ==> [4]
// sequence
fn outlierIndices(xs, k) {
    let a = toList(xs);
    let f = tukeyFences(a, k);
    return enumerate(a) | filter((p) => p[1] < f[0] or p[1] > f[1]) | map((p) => p[0]);
}

//> center([1,2,3]) ==> [-1,0,1]
// sequence
fn center(xs) {
    let a = toList(xs);
    if len(a) == 0 {
        return [];
    }
    let m = sum(a) / len(a);
    return map(a, (x) => x - m);
}

//> standardize([1,3]) ==> [-1,1]
// sequence
fn standardize(xs) {
    let a = toList(xs);
    let d = standardDeviation(a);
    assert(d > 0);
    return map(center(a), (x) => x / d);
}

//> rescale([2,4,6],0,1) ==> [0,0.5,1]
// sequence
fn rescale(xs, lo, hi) {
    let a = toList(xs);
    if len(a) == 0 {
        return [];
    }
    let v = quantile(a, 0);
    let d = spread(a);
    assert(d != 0);
    return map(a, (x) => lo + float((hi - lo) * (x - v)) / float(d));
}

//> normalizeWeights([1,1,2]) ==> [0.25,0.25,0.5]
// sequence
fn normalizeWeights(xs) {
    let a = toList(xs);
    assert(all(a, (x) => x >= 0));
    let s = sum(a);
    assert(s > 0);
    return map(a, (x) => x / s);
}

//> histogram([0,1,3,5],[2,4]) ==> [2,1,1]
// sequence
fn histogram(xs, bounds) {
    return bucketize(xs, bounds) | map(len);
}

//> cumulativeHistogram([0,1,3,5],[2,4]) ==> [2,3,4]
// sequence
fn cumulativeHistogram(xs, bounds) {
    return cumulativeSum(toList(histogram(xs, bounds)));
}

//> covariance([1,3],[2,6]) ==> 2
fn covariance(xs, ys) {
    let a = toList(center(xs));
    let b = toList(center(ys));
    assert(len(a) == len(b) and len(a) > 0);
    return sum(zipWith(a, b, (x, y) => x * y)) / len(a);
}

//> correlation([1,3],[2,6]) ==> 1
fn correlation(xs, ys) {
    let a = toList(xs);
    let b = toList(ys);
    return covariance(a, b) / (standardDeviation(a) * standardDeviation(b));
}

//> spearmanCorrelation([1,2,3],[6,4,2]) ==> -1
fn spearmanCorrelation(xs, ys) {
    let a = toList(averageRanks(xs));
    let b = toList(averageRanks(ys));
    return covariance(a, b) / sqrt(variance(a) * variance(b));
}

//> kendallTau([1,2,3],[6,4,2]) ==> -1
fn kendallTau(xs, ys) {
    let a = toList(xs);
    let b = toList(ys);
    assert(len(a) == len(b));
    mut c = 0;
    mut d = 0;
    mut na = 0;
    mut nb = 0;
    for i in range_iter(0, len(a)) {
        for j in range_iter(i + 1, len(a)) {
            let x = a[j] - a[i];
            let y = b[j] - b[i];
            if x != 0 {
                (na += 1);
            }
            if y != 0 {
                (nb += 1);
            }
            if x * y > 0 {
                (c += 1);
            }
            if x * y < 0 {
                (d += 1);
            }
        }
    }
    return (c - d) / sqrt(na * nb);
}

//> linearFit([1,2,3],[3,5,7]) ==> (2,1)
fn linearFit(xs, ys) {
    let a = toList(xs);
    let b = toList(ys);
    let slope = covariance(a, b) / variance(a);
    return (slope, sum(b) / len(b) - slope * sum(a) / len(a));
}

//> linearDetrend([1,3,5]) ==> [0,0,0]
// sequence
fn linearDetrend(xs) {
    let a = toList(xs);
    let fit = linearFit(toList(range(0, len(a))), a);
    return mapIndexed(a, (i, x) => x - (fit[0] * i + fit[1]));
}

//> residuals([2,5],[1,7]) ==> [1,-2]
// sequence
fn residuals(actual, predicted) {
    let a = toList(actual);
    let b = toList(predicted);
    assert(len(a) == len(b));
    return zipWith(a, b, (x, y) => x - y);
}

//> meanSquaredError([1,3],[2,4]) ==> 1
fn meanSquaredError(xs, ys) {
    let d = toList(residuals(xs, ys));
    assert(len(d) > 0);
    return sumSquares(d) / len(d);
}

//> rootMeanSquaredError([1,3],[2,4]) ==> 1
fn rootMeanSquaredError(xs, ys) {
    return sqrt(meanSquaredError(xs, ys));
}

//> meanAbsoluteError([1,3],[4,4]) ==> 2
fn meanAbsoluteError(xs, ys) {
    let d = toList(residuals(xs, ys));
    return sumAbsolute(d) / len(d);
}

//> rSquared([1,3],[2,2]) ==> 0
fn rSquared(xs, ys) {
    let a = toList(xs);
    return 1 - sumSquares(toList(residuals(a, ys))) / sumSquares(toList(center(a)));
}

//> giniCoefficient([0,2]) ==> 0.5
fn giniCoefficient(xs) {
    let a = toList(orderBy(xs, (x) => x));
    assert(all(a, (x) => x >= 0) and sum(a) > 0);
    let n = len(a);
    return sum(mapIndexed(a, (i, x) => (2 * i + 1 - n) * x)) / (n * sum(a));
}

//> lorenzCurve([0,2]) ==> [(0,0),(0.5,0),(1,1)]
// sequence
fn lorenzCurve(xs) {
    let a = toList(orderBy(xs, (x) => x));
    assert(all(a, (x) => x >= 0) and sum(a) > 0);
    let cum = toList(cumulativeSum(a));
    return prepend(toList(mapIndexed(cum, (i, x) => ((i + 1) / len(a), x / sum(a)))), (0, 0));
}

//> effectiveSampleSize([1,1,1]) ==> 3
fn effectiveSampleSize(xs) {
    let a = toList(xs);
    assert(all(a, (x) => x >= 0));
    return sum(a) ** 2 / sumSquares(a);
}

//> herfindahlIndex([1,1]) ==> 0.5
fn herfindahlIndex(xs) {
    return sumSquares(toList(normalizeWeights(xs)));
}
