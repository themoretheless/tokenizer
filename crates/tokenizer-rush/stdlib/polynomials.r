//> trimPolynomial([1,2,0,0]) ==> [1,2]
// sequence
fn trimPolynomial(xs) {
    let a = toList(xs);
    mut n = len(a);
    while n > 0 and a[n - 1] == 0 {
        (n -= 1);
    }
    return take(a, n);
}

//> polyEvaluate([1,2,3],2) ==> 17
fn polyEvaluate(xs, x) {
    mut v = 0;
    for c in reverse(xs) {
        (v = v * x + c);
    }
    return v;
}

//> polyDerivative([2,3,4]) ==> [3,8]
// sequence
fn polyDerivative(xs) {
    let a = toList(xs);
    return map(range(1, len(a)), (i) => i * a[i]);
}

//> polyIntegral([2,4],3) ==> [3,2,2]
// sequence
fn polyIntegral(xs, constant) {
    return prepend(toList(mapIndexed(xs, (i, c) => float(c) / float(i + 1))), constant);
}

//> polyAdd([1,2],[3,4,5]) ==> [4,6,5]
// sequence
fn polyAdd(xs, ys) {
    return trimPolynomial(toList(map(zipLongest(xs, ys, 0), (p) => p[0] + p[1])));
}

//> polyCompose([1,2,1],[0,2]) ==> [1,4,4]
// sequence
fn polyCompose(xs, ys) {
    let b = toList(ys);
    mut p = [];
    for c in reverse(xs) {
        (p = toList(polyAdd(toList(convolve(p, b)), [c])));
    }
    return p;
}

//> polyPower([1,1],3) ==> [1,3,3,1]
// sequence
fn polyPower(xs, n) {
    assert(n >= 0 and n % 1 == 0);
    mut p = [1];
    mut b = toList(trimPolynomial(xs));
    mut k = n;
    while k > 0 {
        if k % 2 == 1 {
            (p = toList(convolve(p, b)));
        }
        (k = int(k / 2));
        if k > 0 {
            (b = toList(convolve(b, b)));
        }
    }
    return p;
}

//> polyDivMod([-1,0,1],[-1,1]) ==> ([1,1],[])
fn polyDivMod(xs, ys) {
    mut a = toList(map(trimPolynomial(xs), float));
    let b = toList(map(trimPolynomial(ys), float));
    assert(len(b) > 0);
    if len(a) < len(b) {
        return ([], a);
    }
    mut q = toList(tile([0], len(a) - len(b) + 1));
    while len(a) >= len(b) {
        let k = len(a) - len(b);
        let c = a[len(a) - 1] / b[len(b) - 1];
        (q[k] = c);
        for j in range_iter(0, len(b) - 1) {
            (a[k + j] = a[k + j] - b[j] * c);
        }
        (a = toList(trimPolynomial(toList(skipLast(a, 1)))));
    }
    return (toList(trimPolynomial(q)), a);
}

//> polyGcd([-1,0,1],[-1,1]) ==> [-1,1]
// sequence
fn polyGcd(xs, ys) {
    mut a = toList(trimPolynomial(xs));
    mut b = toList(trimPolynomial(ys));
    while len(b) > 0 {
        let rem = polyDivMod(a, b)[1];
        (a = b);
        (b = rem);
    }
    if len(a) == 0 {
        return [];
    }
    let lead = float(a[len(a) - 1]);
    return map(a, (c) => float(c) / lead);
}

//> polyFromRoots([1,2]) ==> [2,-3,1]
// sequence
fn polyFromRoots(roots) {
    mut a = [1];
    for x in roots {
        (a = toList(convolve(a, [- x, 1])));
    }
    return a;
}

//> syntheticDivision([2,-3,1],1) ==> ([-2,1],0)
fn syntheticDivision(xs, x) {
    let a = toList(xs);
    if len(a) == 0 {
        return ([], 0);
    }
    mut carry = a[len(a) - 1];
    mut q = [];
    for c in skip(reverse(a), 1) {
        (q = toList(concat(q, [carry])));
        (carry = c + carry * x);
    }
    return (toList(reverse(q)), carry);
}

//> taylorShift([0,0,1],2) ==> [4,4,1]
// sequence
fn taylorShift(xs, x) {
    return polyCompose(xs, [x, 1]);
}

//> lagrangeInterpolate([(0,1),(1,3),(2,7)],3) ==> 13
fn lagrangeInterpolate(points, x) {
    let a = toList(points);
    assert(isUnique(toList(map(a, (p) => p[0]))));
    mut y = 0;
    for i in range_iter(0, len(a)) {
        mut w = float(a[i][1]);
        for j in range_iter(0, len(a)) {
            if j != i {
                (w *= float(x - a[j][0]) / float(a[i][0] - a[j][0]));
            }
        }
        (y += w);
    }
    return y;
}

//> dividedDifferences([(0,1),(1,3),(2,7)]) ==> [1,2,1]
// sequence
fn dividedDifferences(points) {
    let a = toList(points);
    let xs = toList(map(a, (p) => p[0]));
    assert(isUnique(xs));
    mut d = toList(map(a, (p) => float(p[1])));
    fn emit(k) {
        mut out = [];
        (out = toList(concat(out, [d[0]])));
        mut next = [];
        for i in range_iter(0, len(d) - 1) {
            (next = toList(concat(next, [float(d[i + 1] - d[i]) / float(xs[i + k + 1] - xs[i])])));
        }
        (d = next);
        return out;
    }
    return flat_map(range_iter(0, len(a)), emit);
}

//> piecewiseLinear([(0,1),(2,5),(4,7)],1) ==> 3
fn piecewiseLinear(points, x) {
    let a = toList(orderBy(points, (p) => p[0]));
    let ks = toList(map(a, (p) => p[0]));
    assert(len(a) > 0 and isUnique(ks));
    if x <= ks[0] {
        return a[0][1];
    }
    if x >= ks[len(a) - 1] {
        return a[len(a) - 1][1];
    }
    let j = upperBound(ks, x);
    let l = a[j - 1];
    let h = a[j];
    return l[1] + float((x - l[0]) * (h[1] - l[1])) / float(h[0] - l[0]);
}

//> finiteDifferenceTable([1,4,9]) ==> [[1,4,9],[3,5],[2]]
// sequence
fn finiteDifferenceTable(xs) {
    mut a = toList(xs);
    mut out = [];
    while len(a) > 0 {
        (out = toList(concat(out, [a])));
        (a = toList(differences(a)));
    }
    return out;
}

//> extrapolateNext([1,4,9]) ==> 16
fn extrapolateNext(xs) {
    let rows = toList(finiteDifferenceTable(xs));
    assert(len(rows) > 0);
    return sum(rows, (r) => r[len(r) - 1]);
}

//> rationalEvaluate([1,1],[1,-1],2) ==> -3
fn rationalEvaluate(numerator, denominator, x) {
    return float(polyEvaluate(numerator, x)) / float(polyEvaluate(denominator, x));
}

//> bernsteinEvaluate([1,3,9],0.5) ==> 4
fn bernsteinEvaluate(coeffs, t) {
    mut a = toList(coeffs);
    assert(len(a) > 0);
    while len(a) > 1 {
        (a = toList(map(pairwise(a), (p) => (1 - t) * p[0] + t * p[1])));
    }
    return a[0];
}

//> seriesReciprocal([1,-1],4) ==> [1,1,1,1]
// sequence
fn seriesReciprocal(xs, n) {
    let a = toList(xs);
    assert(len(a) > 0 and a[0] != 0 and n >= 0 and n % 1 == 0);
    mut out = [];
    for k in range_iter(0, n) {
        mut v = if k == 0 { 1 } else { 0 };
        for j in range_iter(1, k + 1) {
            if j < len(a) {
                (v -= a[j] * out[k - j]);
            }
        }
        (out = toList(concat(out, [float(v) / float(a[0])])));
    }
    return out;
}

//> linearRecurrence([0,1],[1,1],7) ==> [0,1,1,2,3,5,8]
// sequence
fn linearRecurrence(seed, coeffs, n) {
    mut a = toList(seed);
    let c = toList(coeffs);
    assert(len(a) > 0 and len(c) == len(a) and n >= 0 and n % 1 == 0);
    while len(a) < n {
        (a = toList(concat(a, [innerProduct(c, toList(reverse(toList(takeLast(a, len(c))))))])));
    }
    return take(a, n);
}

//> cyclicConvolution([1,2,3],[1,1,0]) ==> [4,3,5]
// sequence
fn cyclicConvolution(xs, ys) {
    let a = toList(xs);
    let b = toList(ys);
    assert(len(a) == len(b));
    mut out = toList(tile([0], len(a)));
    for i in range_iter(0, len(a)) {
        for j in range_iter(0, len(b)) {
            let k = (i + j) % len(a);
            (out[k] = out[k] + a[i] * b[j]);
        }
    }
    return out;
}

//> complexProduct([1,2],[3,4]) ==> [-5,10]
// sequence
fn complexProduct(xs, ys) {
    let a = toList(xs);
    let b = toList(ys);
    assert(len(a) == 2 and len(b) == 2);
    return [a[0] * b[0] - a[1] * b[1], a[0] * b[1] + a[1] * b[0]];
}

//> complexQuotient([2,4],[0,2]) ==> [2,-1]
// sequence
fn complexQuotient(xs, ys) {
    let b = toList(ys);
    assert(len(b) == 2);
    let z = toList(complexProduct(xs, [b[0], - b[1]]));
    let d = float(sumSquares(b));
    return map(z, (x) => float(x) / d);
}

//> complexConjugates([[1,2],[0,-1]]) ==> [[1,-2],[0,1]]
// sequence
fn complexConjugates(xs) {
    return map(xs, (z) => [z[0], - z[1]]);
}

//> dft([1,0]) ==> [[1,0],[1,0]]
// sequence
fn dft(xs) {
    let a = toList(xs);
    fn emit(k) {
        mut re = 0;
        mut im = 0;
        for i in range_iter(0, len(a)) {
            let phase = - 6.283185307179586 * k * i / len(a);
            (re += a[i] * cos(phase));
            (im += a[i] * sin(phase));
        }
        return [re, im];
    }
    return map(range_iter(0, len(a)), emit);
}

//> inverseDft([[2,0]]) ==> [[2,0]]
// sequence
fn inverseDft(xs) {
    let a = toList(xs);
    fn emit(i) {
        mut re = 0;
        mut im = 0;
        for k in range_iter(0, len(a)) {
            let phase = 6.283185307179586 * k * i / len(a);
            let z = toList(complexProduct(a[k], [cos(phase), sin(phase)]));
            (re += z[0]);
            (im += z[1]);
        }
        return [re / len(a), im / len(a)];
    }
    return map(range_iter(0, len(a)), emit);
}

//> powerSpectrum([1,0]) ==> [0.5,0.5]
// sequence
fn powerSpectrum(xs) {
    let a = toList(xs);
    return map(dft(a), (z) => sumSquares(z) / len(a));
}
