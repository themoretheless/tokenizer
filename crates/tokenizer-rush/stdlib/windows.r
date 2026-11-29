//> rolling([1,2,3],2,sum) ==> [3,5]
// sequence
fn rolling(xs, width, f) {
    return map(window(xs, width), f);
}

//> expanding([2,4,6],sum) ==> [2,6,12]
// sequence
fn expanding(xs, f) {
    mut p = [];
    fn emit(x) {
        (p = toList(concat(p, [x])));
        return f(p);
    }
    return map(xs, emit);
}

//> chunkExact([1,2,3,4,5],2) ==> ([[1,2],[3,4]],[5])
fn chunkExact(xs, n) {
    let a = toList(chunk(xs, n));
    if len(a) == 0 {
        return ([], []);
    }
    let tail = a[len(a) - 1];
    if len(tail) == n {
        return (a, []);
    }
    return (toList(take(a, len(a) - 1)), tail);
}

//> balancedChunks([1,2,3,4,5],3) ==> [[1,2],[3,4],[5]]
// sequence
fn balancedChunks(xs, k) {
    assert(k > 0 and k % 1 == 0);
    let a = toList(xs);
    let q = int(len(a) / k);
    let r = len(a) % k;
    mut pos = 0;
    fn emit(i) {
        mut out = [];
        let n = if i < r { q + 1 } else { q };
        (out = toList(concat(out, [toList(slice(a, pos, pos + n))])));
        (pos += n);
        return out;
    }
    return flat_map(range_iter(0, k), emit);
}

//> roundRobinBuckets([1,2,3,4,5],2) ==> [[1,3,5],[2,4]]
// sequence
fn roundRobinBuckets(xs, k) {
    assert(k > 0 and k % 1 == 0);
    mut out = toList(map(range(0, k), (i) => []));
    mut i = 0;
    for x in xs {
        let pos = i % k;
        (out[pos] = toList(append(out[pos], x)));
        (i += 1);
    }
    return out;
}

//> circularWindows([1,2,3],2) ==> [[1,2],[2,3],[3,1]]
// sequence
fn circularWindows(xs, n) {
    assert(n > 0 and n % 1 == 0);
    let a = toList(xs);
    fn emit(i) {
        mut row = [];
        for j in range_iter(0, n) {
            (row = toList(concat(row, [a[(i + j) % len(a)]])));
        }
        return row;
    }
    return map(range_iter(0, len(a)), emit);
}

//> centeredWindows([1,2,3],1) ==> [[1,2],[1,2,3],[2,3]]
// sequence
fn centeredWindows(xs, radius) {
    assert(radius >= 0 and radius % 1 == 0);
    let a = toList(xs);
    fn emit(i) {
        let lo = if i > radius { i - radius } else { 0 };
        return toList(slice(a, lo, i + radius + 1));
    }
    return map(range_iter(0, len(a)), emit);
}

//> sessionWindows([0,2,5,12,14],4) ==> [[0,2,5],[12,14]]
// sequence
fn sessionWindows(times, gap) {
    assert(gap >= 0);
    fn boundary(a, b) {
        assert(a <= b);
        return b - a > gap;
    }
    return splitWhen(times, boundary);
}

//> windowBounds([1,2,3,4,5],3,2) ==> [(0,3),(2,5)]
// sequence
fn windowBounds(xs, width, step) {
    return mapIndexed(window(xs, width, step), (i, w) => (i * step, i * step + width));
}

//> lag([1,2,3],1,0) ==> [0,1,2]
// sequence
fn lag(xs, n, fill) {
    assert(n >= 0 and n % 1 == 0);
    if n == 0 {
        return iter(xs);
    }
    mut buffer = [];
    mut i = 0;
    fn emit(x) {
        if len(buffer) < n {
            (buffer = toList(concat(buffer, [x])));
            return fill;
        }
        let result = buffer[i];
        (buffer[i] = x);
        (i = (i + 1) % n);
        return result;
    }
    return map(xs, emit);
}

//> lead([1,2,3],1,0) ==> [2,3,0]
// sequence
fn lead(xs, n, fill) {
    assert(n >= 0 and n % 1 == 0);
    mut buffered = 0;
    fn emit(p) {
        let Some(x) = p else {
            return map(range(0, buffered), (i) => fill);
        }
        if buffered < n {
            (buffered += 1);
            return [];
        }
        return [x];
    }
    return flat_map(concat(map(xs, Some), [None()]), emit);
}

//> differences([1,4,9]) ==> [3,5]
// sequence
fn differences(xs) {
    return pairwise(xs) | map((p) => p[1] - p[0]);
}

//> lagDifferences([1,3,6,10],2) ==> [5,7]
// sequence
fn lagDifferences(xs, lagSize) {
    assert(lagSize >= 0 and lagSize % 1 == 0);
    return map(window(xs, lagSize + 1), (w) => w[lagSize] - w[0]);
}

//> ratios([2,6,3]) ==> [3,0.5]
// sequence
fn ratios(xs) {
    return pairwise(xs) | map((p) => p[1] / p[0]);
}

//> percentChanges([2,3,6]) ==> [50,100]
// sequence
fn percentChanges(xs) {
    return ratios(xs) | map((x) => 100 * (x - 1));
}

//> cumulativeSum([2,3,4]) ==> [2,5,9]
// sequence
fn cumulativeSum(xs) {
    mut s = 0;
    fn emit(x) {
        (s += x);
        return s;
    }
    return map(xs, emit);
}

//> cumulativeProduct([2,3,4]) ==> [2,6,24]
// sequence
fn cumulativeProduct(xs) {
    mut s = 1;
    fn emit(x) {
        (s *= x);
        return s;
    }
    return map(xs, emit);
}

//> runningMin([3,4,1,2]) ==> [3,3,1,1]
// sequence
fn runningMin(xs) {
    mut best = 0;
    mut index = - 1;
    fn emit(x) {
        (index += 1);
        if index == 0 or x < best {
            (best = x);
        }
        return best;
    }
    return map(xs, emit);
}

//> runningMax([3,4,1,5]) ==> [3,4,4,5]
// sequence
fn runningMax(xs) {
    mut best = 0;
    mut index = - 1;
    fn emit(x) {
        (index += 1);
        if index == 0 or x > best {
            (best = x);
        }
        return best;
    }
    return map(xs, emit);
}

//> runningMean([2,4,6]) ==> [2,3,4]
// sequence
fn runningMean(xs) {
    mut avg = 0;
    mut index = - 1;
    fn emit(x) {
        (index += 1);
        (avg += (x - avg) / (index + 1));
        return avg;
    }
    return map(xs, emit);
}

//> movingAverage([2,4,8],2) ==> [3,6]
// sequence
fn movingAverage(xs, n) {
    return rolling(xs, n, (w) => sum(w) / len(w));
}

//> exponentialMovingAverage([2,6,8],0.5) ==> [2,4,6]
// sequence
fn exponentialMovingAverage(xs, alpha) {
    assert(alpha >= 0 and alpha <= 1);
    mut m = 0;
    mut index = - 1;
    fn emit(x) {
        (index += 1);
        (m = if index == 0 { x } else { alpha * x + (1 - alpha) * m });
        return m;
    }
    return map(xs, emit);
}

//> weightedMovingAverage([2,6,10],[1,3]) ==> [5,9]
// sequence
fn weightedMovingAverage(xs, weights) {
    let w = toList(weights);
    let denom = sum(w);
    assert(denom != 0);
    return rolling(xs, len(w), (row) => sum(zipWith(row, w, (a, b) => a * b)) / denom);
}

//> medianFilter([1,99,2,3],3) ==> [2,3]
// sequence
fn medianFilter(xs, n) {
    return rolling(xs, n, (w) => quantile(w, 0.5));
}

//> movingRange([1,4,2,8],3) ==> [3,6]
// sequence
fn movingRange(xs, n) {
    return rolling(xs, n, (w) => spread(w));
}

//> hampelFilter([2,2,99,2,2],1,3) ==> [2,2,2,2,2]
// sequence
fn hampelFilter(xs, radius, threshold) {
    let a = toList(xs);
    assert(threshold >= 0);
    let ws = toList(centeredWindows(a, radius));
    return mapIndexed(ws, (i, w) => if sqrt((a[i] - quantile(w, 0.5)) ** 2) > threshold * 1.4826 * medianAbsoluteDeviation(w) { quantile(w, 0.5) } else { a[i] });
}

//> convolve([1,2,3],[1,2]) ==> [1,4,7,6]
// sequence
fn convolve(xs, kernel) {
    let a = toList(xs);
    let b = toList(kernel);
    if len(a) == 0 or len(b) == 0 {
        return [];
    }
    mut out = toList(tile([0], len(a) + len(b) - 1));
    for i in range_iter(0, len(a)) {
        for j in range_iter(0, len(b)) {
            (out[i + j] = out[i + j] + a[i] * b[j]);
        }
    }
    return out;
}

//> crossCorrelation([1,2],[2,1]) ==> [1,4,4]
// sequence
fn crossCorrelation(xs, ys) {
    return convolve(xs, toList(reverse(ys)));
}

//> autocorrelation([1,2,3],1) ==> 0
fn autocorrelation(xs, lagSize) {
    let a = toList(xs);
    assert(lagSize >= 0 and lagSize < len(a));
    let mean = sum(a) / len(a);
    let d = toList(map(a, (x) => x - mean));
    let den = sum(d, (x) => x * x);
    assert(den > 0);
    return sum(zipWith(d, toList(skip(d, lagSize)), (x, y) => x * y)) / den;
}

//> downsampleMean([1,3,5,7,9],2) ==> [2,6,9]
// sequence
fn downsampleMean(xs, n) {
    return chunk(xs, n) | map((w) => sum(w) / len(w));
}

//> upsampleZeros([2,3],3) ==> [2,0,0,3,0,0]
// sequence
fn upsampleZeros(xs, n) {
    assert(n >= 1 and n % 1 == 0);
    fn emit(x) {
        mut out = [];
        (out = toList(concat(out, toList(padEnd([x], n, 0)))));
        return out;
    }
    return flat_map(xs, emit);
}

//> linearResample([0,4],3) ==> [0,2,4]
// sequence
fn linearResample(xs, n) {
    let a = toList(xs);
    assert(n >= 0 and n % 1 == 0);
    if n == 0 or len(a) == 0 {
        return [];
    }
    if n == 1 {
        return [a[0]];
    }
    fn emit(i) {
        let t = i * (len(a) - 1) / (n - 1);
        let j = int(t);
        let k = if j + 1 < len(a) { j + 1 } else { j };
        return a[j] + (a[k] - a[j]) * (t - j);
    }
    return map(range_iter(0, n), emit);
}

//> zeroCrossings([-2,-1,3,-4]) ==> [2,3]
// sequence
fn zeroCrossings(xs) {
    let a = toList(xs);
    fn emit(i) {
        mut out = [];
        if a[i - 1] < 0 and a[i] >= 0 or a[i - 1] >= 0 and a[i] < 0 {
            (out = toList(concat(out, [i])));
        }
        return out;
    }
    return flat_map(range_iter(1, len(a)), emit);
}

//> localMaxima([0,3,1,4,2]) ==> [1,3]
// sequence
fn localMaxima(xs) {
    return window(xs, 3) | enumerate | filter((p) => p[1][1] > p[1][0] and p[1][1] > p[1][2]) | map((p) => p[0] + 1);
}

//> localMinima([4,1,3,0,2]) ==> [1,3]
// sequence
fn localMinima(xs) {
    return window(xs, 3) | enumerate | filter((p) => p[1][1] < p[1][0] and p[1][1] < p[1][2]) | map((p) => p[0] + 1);
}

//> drawdowns([10,8,12,9]) ==> [0,2,0,3]
// sequence
fn drawdowns(xs) {
    let a = toList(xs);
    return zipWith(toList(runningMax(a)), a, (p, x) => p - x);
}

//> totalVariation([1,4,2]) ==> 5
fn totalVariation(xs) {
    return sum(differences(xs), (v) => if v < 0 { - v } else { v });
}

//> trapezoid([0,2,4],1) ==> 4
fn trapezoid(xs, dx) {
    return sum(pairwise(xs), (p) => (p[0] + p[1]) * dx / 2);
}

//> cumulativeIntegral([0,2,4],1) ==> [0,1,4]
// sequence
fn cumulativeIntegral(xs, dx) {
    let a = toList(xs);
    if len(a) == 0 {
        return [];
    }
    return prepend(toList(cumulativeSum(toList(map(pairwise(a), (p) => (p[0] + p[1]) * dx / 2)))), 0);
}

//> gradient([0,1,4],1) ==> [1,2,3]
// sequence
fn gradient(xs, dx) {
    let a = toList(xs);
    assert(dx != 0);
    if len(a) < 2 {
        return map(a, (x) => 0);
    }
    mut out = [(a[1] - a[0]) / dx];
    for i in range_iter(1, len(a) - 1) {
        (out = toList(concat(out, [(a[i + 1] - a[i - 1]) / (2 * dx)])));
    }
    return append(out, (a[len(a) - 1] - a[len(a) - 2]) / dx);
}

//> forwardFill([null,2,null,4],0) ==> [0,2,2,4]
// sequence
fn forwardFill(xs, initial) {
    mut v = initial;
    fn emit(x) {
        if x != null {
            (v = x);
        }
        return v;
    }
    return map(xs, emit);
}

//> backwardFill([null,2,null],0) ==> [2,2,0]
// sequence
fn backwardFill(xs, finalValue) {
    return reverse(toList(forwardFill(toList(reverse(xs)), finalValue)));
}

//> interpolateMissing([0,null,null,6]) ==> [0,2,4,6]
// sequence
fn interpolateMissing(xs) {
    mut a = toList(xs);
    mut prev = - 1;
    for i in range_iter(0, len(a)) {
        if a[i] != null {
            if prev >= 0 {
                for j in range_iter(prev + 1, i) {
                    (a[j] = a[prev] + (a[i] - a[prev]) * (j - prev) / (i - prev));
                }
            }
            (prev = i);
        }
    }
    return a;
}
