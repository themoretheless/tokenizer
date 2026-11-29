//> matrixShape([[1,2],[3,4]]) ==> (2,2)
fn matrixShape(rows) {
    let a = toList(rows);
    if len(a) == 0 {
        return (0, 0);
    }
    let n = len(a[0]);
    assert(all(a, (r) => len(r) == n));
    return (len(a), n);
}

//> transpose([[1,2,3],[4,5,6]]) ==> [[1,4],[2,5],[3,6]]
// sequence
fn transpose(rows) {
    let a = toList(rows);
    let s = matrixShape(a);
    return map(range(0, s[1]), (i) => toList(map(a, (r) => r[i])));
}

//> reshape([1,2,3,4],2,2) ==> [[1,2],[3,4]]
// sequence
fn reshape(xs, rows, cols) {
    let a = toList(xs);
    assert(rows >= 0 and cols >= 0 and rows % 1 == 0 and cols % 1 == 0 and rows * cols == len(a));
    return map(range(0, rows), (i) => toList(slice(a, i * cols, (i + 1) * cols)));
}

//> diagonal([[1,2],[3,4]]) ==> [1,4]
// sequence
fn diagonal(rows) {
    let a = toList(rows);
    let s = matrixShape(a);
    mut out = [];
    for i in range_iter(0, s[0]) {
        if i == s[1] {
            break;
        }
        (out = toList(concat(out, [a[i][i]])));
    }
    return out;
}

//> antiDiagonal([[1,2],[3,4]]) ==> [2,3]
// sequence
fn antiDiagonal(rows) {
    let a = toList(rows);
    let s = matrixShape(a);
    mut out = [];
    for i in range_iter(0, s[0]) {
        if i == s[1] {
            break;
        }
        (out = toList(concat(out, [a[i][s[1] - i - 1]])));
    }
    return out;
}

//> fromDiagonal([2,3],0) ==> [[2,0],[0,3]]
// sequence
fn fromDiagonal(xs, fill) {
    let a = toList(xs);
    return mapIndexed(a, (i, v) => toList(replaceAt(toList(tile([fill], len(a))), i, v)));
}

//> matrixTrace([[1,2],[3,4]]) ==> 5
fn matrixTrace(rows) {
    let a = toList(rows);
    let s = matrixShape(a);
    assert(s[0] == s[1]);
    return sum(diagonal(a));
}

//> rowSums([[1,2],[3,4]]) ==> [3,7]
// sequence
fn rowSums(rows) {
    return map(toList(rows), sum);
}

//> columnSums([[1,2],[3,4]]) ==> [4,6]
// sequence
fn columnSums(rows) {
    return rowSums(toList(transpose(rows)));
}

//> matrixMap([[1,2],[3,4]],(r,c,x)=>r+c+x) ==> [[1,3],[4,6]]
// sequence
fn matrixMap(rows, f) {
    return mapIndexed(rows, (i, row) => toList(mapIndexed(row, (j, v) => f(i, j, v))));
}

//> matrixZip([[1,2]],[[4,3]],(a,b)=>a+b) ==> [[5,5]]
// sequence
fn matrixZip(xs, ys, f) {
    let a = toList(xs);
    let b = toList(ys);
    assert(matrixShape(a) == matrixShape(b));
    return zipWith(a, b, (r, s) => toList(zipWith(r, s, f)));
}

//> matmul([[1,2],[3,4]],[[1],[2]]) ==> [[5],[11]]
// sequence
fn matmul(xs, ys) {
    let a = toList(xs);
    let b = toList(ys);
    assert(matrixShape(a)[1] == matrixShape(b)[0]);
    let cols = toList(transpose(b));
    return map(a, (row) => toList(map(cols, (c) => innerProduct(row, c))));
}

//> matvec([[1,2],[3,4]],[2,1]) ==> [4,10]
// sequence
fn matvec(rows, v) {
    let a = toList(v);
    return map(toList(rows), (r) => innerProduct(r, a));
}

//> outerProduct([2,3],[1,4]) ==> [[2,8],[3,12]]
// sequence
fn outerProduct(xs, ys) {
    let b = toList(ys);
    return map(xs, (x) => toList(map(b, (y) => x * y)));
}

//> innerProduct([1,2],[3,4]) ==> 11
fn innerProduct(xs, ys) {
    let a = toList(xs);
    let b = toList(ys);
    assert(len(a) == len(b));
    return sum(zipWith(a, b, (x, y) => x * y));
}

//> kroneckerProduct([[1,2]],[[3],[4]]) ==> [[3,6],[4,8]]
// sequence
fn kroneckerProduct(xs, ys) {
    let a = toList(xs);
    let b = toList(ys);
    matrixShape(a);
    matrixShape(b);
    fn emit(r) {
        mut out = [];
        for s in b {
            mut row = [];
            for x in r {
                (row = toList(concat(row, toList(map(s, (y) => x * y)))));
            }
            (out = toList(concat(out, [row])));
        }
        return out;
    }
    return flat_map(a, emit);
}

//> hadamardProduct([[1,2]],[[3,4]]) ==> [[3,8]]
// sequence
fn hadamardProduct(xs, ys) {
    return matrixZip(xs, ys, (a, b) => a * b);
}

//> gramMatrix([[1,2],[2,1]]) ==> [[5,4],[4,5]]
// sequence
fn gramMatrix(rows) {
    let a = toList(rows);
    return matmul(a, toList(transpose(a)));
}

//> covarianceMatrix([[1,2],[3,6]]) ==> [[1,2],[2,4]]
// sequence
fn covarianceMatrix(rows) {
    let cols = toList(transpose(rows));
    return map(cols, (a) => toList(map(cols, (b) => covariance(a, b))));
}

//> correlationMatrix([[1,2],[3,6]]) ==> [[1,1],[1,1]]
// sequence
fn correlationMatrix(rows) {
    let cols = toList(transpose(rows));
    return map(cols, (a) => toList(map(cols, (b) => correlation(a, b))));
}

//> centerColumns([[1,2],[3,6]]) ==> [[-1,-2],[1,2]]
// sequence
fn centerColumns(rows) {
    return transpose(toList(map(transpose(rows), (xs) => toList(center(xs)))));
}

//> standardizeColumns([[1,2],[3,6]]) ==> [[-1,-1],[1,1]]
// sequence
fn standardizeColumns(rows) {
    return transpose(toList(map(transpose(rows), (xs) => toList(standardize(xs)))));
}

//> identityLike([[9,8],[7,6]]) ==> [[1,0],[0,1]]
// sequence
fn identityLike(rows) {
    return matrixMap(rows, (i, j, x) => if i == j { 1 } else { 0 });
}

//> lowerTriangle([[1,2],[3,4]],0) ==> [[1,0],[3,4]]
// sequence
fn lowerTriangle(rows, k) {
    return matrixMap(rows, (i, j, x) => if j - i <= k { x } else { 0 });
}

//> upperTriangle([[1,2],[3,4]],0) ==> [[1,2],[0,4]]
// sequence
fn upperTriangle(rows, k) {
    return matrixMap(rows, (i, j, x) => if j - i >= k { x } else { 0 });
}

//> matrixBand([[1,2],[3,4]],0,0) ==> [[1,0],[0,4]]
// sequence
fn matrixBand(rows, lo, hi) {
    assert(lo <= hi);
    return matrixMap(rows, (i, j, x) => if j - i >= lo and j - i <= hi { x } else { 0 });
}

//> rotateMatrix([[1,2,3],[4,5,6]],1) ==> [[4,1],[5,2],[6,3]]
// sequence
fn rotateMatrix(rows, turns) {
    mut a = toList(rows);
    matrixShape(a);
    assert(turns % 1 == 0);
    for i in range_iter(0, (turns % 4 + 4) % 4) {
        (a = toList(transpose(toList(reverse(a)))));
    }
    return a;
}

//> submatrix([[1,2],[3,4]],[1,0],[1]) ==> [[4],[2]]
// sequence
fn submatrix(rows, rowIndices, colIndices) {
    let cols = toList(colIndices);
    return map(gather(rows, rowIndices), (r) => toList(gather(r, cols)));
}

//> deleteRowColumn([[1,2],[3,4]],0,1) ==> [[3]]
// sequence
fn deleteRowColumn(rows, i, j) {
    return map(removeAt(rows, i), (r) => toList(removeAt(r, j)));
}

//> augmentMatrix([[1],[2]],[[3,4],[5,6]]) ==> [[1,3,4],[2,5,6]]
// sequence
fn augmentMatrix(xs, ys) {
    let a = toList(xs);
    let b = toList(ys);
    assert(matrixShape(a)[0] == matrixShape(b)[0]);
    return zipWith(a, b, (x, y) => toList(concat(x, y)));
}

//> blockDiagonal([[[1]],[[2,3]]],0) ==> [[1,0,0],[0,2,3]]
// sequence
fn blockDiagonal(blocks, fill) {
    let a = toList(blocks);
    let widths = toList(map(a, (m) => matrixShape(m)[1]));
    let total = sum(widths);
    mut offset = 0;
    fn emit(b) {
        mut out = [];
        for row in b {
            (out = toList(concat(out, [toList(padEnd(toList(concat(tile([fill], offset), row)), total, fill))])));
        }
        (offset += matrixShape(b)[1]);
        return out;
    }
    return flat_map(a, emit);
}

//> stackDepth([[[1,2]],[[3,4]]]) ==> [[[1,3],[2,4]]]
// sequence
fn stackDepth(matrices) {
    let a = toList(matrices);
    if len(a) == 0 {
        return [];
    }
    let shape = matrixShape(a[0]);
    assert(all(a, (m) => matrixShape(m) == shape));
    return matrixMap(a[0], (i, j, x) => toList(map(a, (m) => m[i][j])));
}

//> toTriplets([[0,2],[3,0]]) ==> [(0,1,2),(1,0,3)]
// sequence
fn toTriplets(rows) {
    let a = toList(rows);
    let s = matrixShape(a);
    fn emit(i) {
        mut out = [];
        for j in range_iter(0, s[1]) {
            if a[i][j] != 0 {
                (out = toList(concat(out, [(i, j, a[i][j])])));
            }
        }
        return out;
    }
    return flat_map(range_iter(0, s[0]), emit);
}

//> fromTriplets([(0,1,2),(1,0,3)],2,2) ==> [[0,2],[3,0]]
// sequence
fn fromTriplets(xs, h, w) {
    mut a = toList(tile([toList(tile([0], w))], h));
    for p in xs {
        (a[p[0]][p[1]] = a[p[0]][p[1]] + p[2]);
    }
    return a;
}

//> toCsr([[0,2],[3,0]]) ==> ([0,1,2],[1,0],[2,3])
fn toCsr(rows) {
    let a = toList(rows);
    matrixShape(a);
    mut offsets = [0];
    mut indices = [];
    mut vals = [];
    for r in a {
        for j in range_iter(0, len(r)) {
            if r[j] != 0 {
                (indices = toList(concat(indices, [j])));
                (vals = toList(concat(vals, [r[j]])));
            }
        }
        (offsets = toList(concat(offsets, [len(vals)])));
    }
    return (offsets, indices, vals);
}

//> fromCsr(([0,1,2],[1,0],[2,3]),2) ==> [[0,2],[3,0]]
// sequence
fn fromCsr(csr, width) {
    let (p, ix, vs) = csr;
    assert(len(p) > 0 and p[0] == 0 and p[len(p) - 1] == len(ix) and len(ix) == len(vs) and isSorted(p));
    fn emit(i) {
        mut row = toList(tile([0], width));
        for j in range_iter(p[i], p[i + 1]) {
            (row[ix[j]] = row[ix[j]] + vs[j]);
        }
        return row;
    }
    return map(range_iter(0, len(p) - 1), emit);
}

//> spiralOrder([[1,2,3],[4,5,6]]) ==> [1,2,3,6,5,4]
// sequence
fn spiralOrder(rows) {
    mut a = toList(rows);
    matrixShape(a);
    mut out = [];
    while len(a) > 0 and len(a[0]) > 0 {
        (out = toList(concat(out, a[0])));
        (a = toList(rotateMatrix(toList(skip(a, 1)), - 1)));
    }
    return out;
}

//> snakeOrder([[1,2,3],[4,5,6]]) ==> [1,2,3,6,5,4]
// sequence
fn snakeOrder(rows) {
    return flatten(toList(mapIndexed(rows, (i, r) => if i % 2 == 0 { r } else { toList(reverse(r)) })));
}

//> summedAreaTable([[1,2],[3,4]]) ==> [[1,3],[4,10]]
// sequence
fn summedAreaTable(rows) {
    return transpose(toList(map(transpose(toList(map(toList(rows), (xs) => toList(cumulativeSum(xs))))), (xs) => toList(cumulativeSum(xs)))));
}

//> boxSum([[1,3],[4,10]],0,1,2,2) ==> 6
fn boxSum(sat, top, left, bottom, right) {
    assert(top >= 0 and left >= 0 and bottom >= top and right >= left);
    if bottom == top or right == left {
        return 0;
    }
    let v = sat[bottom - 1][right - 1];
    let a = if top == 0 { 0 } else { sat[top - 1][right - 1] };
    let b = if left == 0 { 0 } else { sat[bottom - 1][left - 1] };
    let c = if top == 0 or left == 0 { 0 } else { sat[top - 1][left - 1] };
    return v - a - b + c;
}

//> matrixWindows([[1,2,3],[4,5,6]],2,2) ==> [[[1,2],[4,5]],[[2,3],[5,6]]]
// sequence
fn matrixWindows(rows, h, w) {
    let a = toList(rows);
    let s = matrixShape(a);
    assert(h > 0 and w > 0 and h % 1 == 0 and w % 1 == 0);
    fn emit(i) {
        mut out = [];
        for j in range_iter(0, s[1] - w + 1) {
            (out = toList(concat(out, [toList(map(slice(a, i, i + h), (r) => toList(slice(r, j, j + w))))])));
        }
        return out;
    }
    return flat_map(range_iter(0, s[0] - h + 1), emit);
}

//> convolve2d([[1,2],[3,4]],[[1,1]]) ==> [[3],[7]]
// sequence
fn convolve2d(rows, kernel) {
    let a = toList(rows);
    let k = toList(rotateMatrix(kernel, 2));
    let s = matrixShape(a);
    let t = matrixShape(k);
    assert(t[0] > 0 and t[1] > 0);
    fn emit(i) {
        mut row = [];
        for j in range_iter(0, s[1] - t[1] + 1) {
            mut v = 0;
            for y in range_iter(0, t[0]) {
                for x in range_iter(0, t[1]) {
                    (v += a[i + y][j + x] * k[y][x]);
                }
            }
            (row = toList(concat(row, [v])));
        }
        return row;
    }
    return map(range_iter(0, s[0] - t[0] + 1), emit);
}

//> isSymmetric([[1,2],[2,3]]) ==> true
fn isSymmetric(rows) {
    let a = toList(rows);
    return a == toList(transpose(a));
}

//> frobeniusNorm([[3,0],[0,4]]) ==> 5
fn frobeniusNorm(rows) {
    return sqrt(sumSquares(toList(flatten(rows))));
}

//> matrixPower([[1,1],[0,1]],3) ==> [[1,3],[0,1]]
// sequence
fn matrixPower(rows, n) {
    let a = toList(rows);
    let s = matrixShape(a);
    assert(s[0] == s[1] and n >= 0 and n % 1 == 0);
    mut base = a;
    mut power = n;
    mut out = toList(identityLike(a));
    while power > 0 {
        if power % 2 == 1 {
            (out = toList(matmul(out, base)));
        }
        (power = int(power / 2));
        if power > 0 {
            (base = toList(matmul(base, base)));
        }
    }
    return out;
}

//> rowEchelon([[2,4],[1,3]]) ==> [[1,2],[0,1]]
// sequence
fn rowEchelon(rows) {
    mut a = toList(map(toList(rows), (r) => toList(map(r, float))));
    let s = matrixShape(a);
    mut lead = 0;
    for j in range_iter(0, s[1]) {
        if lead == s[0] {
            break;
        }
        mut p = lead;
        for i in range_iter(lead, s[0]) {
            if a[i][j] ** 2 > a[p][j] ** 2 {
                (p = i);
            }
        }
        if a[p][j] != 0 {
            (a = toList(swapAt(a, p, lead)));
            let scale = a[lead][j];
            (a[lead] = toList(map(a[lead], (x) => x / scale)));
            let row = a[lead];
            for i in range_iter(lead + 1, s[0]) {
                let q = a[i][j];
                (a[i] = toList(zipWith(a[i], row, (x, y) => x - q * y)));
            }
            (lead += 1);
        }
    }
    return a;
}

//> reducedRowEchelon([[2,4],[1,3]]) ==> [[1,0],[0,1]]
// sequence
fn reducedRowEchelon(rows) {
    mut a = toList(rowEchelon(rows));
    for i in reverse(toList(range(0, len(a)))) {
        let row = a[i];
        let Some(k) = first(range(0, len(row)), (j) => row[j] != 0) else {
            continue;
        }
        for j in range_iter(0, i) {
            let q = a[j][k];
            (a[j] = toList(zipWith(a[j], row, (x, y) => x - q * y)));
        }
    }
    return a;
}

//> matrixRank([[1,2],[2,4]]) ==> 1
fn matrixRank(rows) {
    return count(rowEchelon(rows), (r) => any(r, (x) => x != 0));
}

//> matrixInverse([[2,0],[0,4]]) ==> Some([[0.5,0],[0,0.25]])
fn matrixInverse(rows) {
    let a = toList(rows);
    let s = matrixShape(a);
    assert(s[0] == s[1]);
    let ident = toList(identityLike(a));
    let aug = toList(reducedRowEchelon(toList(augmentMatrix(a, ident))));
    if toList(map(aug, (r) => toList(take(r, s[0])))) != ident {
        return None();
    }
    return Some(toList(map(aug, (r) => toList(skip(r, s[0])))));
}

//> determinant([[1,2],[3,4]]) ==> -2
fn determinant(rows) {
    let a = toList(rows);
    let s = matrixShape(a);
    assert(s[0] == s[1]);
    if s[0] == 0 {
        return 1;
    }
    if s[0] == 1 {
        return a[0][0];
    }
    mut out = 0;
    mut sign = 1;
    for j in range_iter(0, s[0]) {
        (out += sign * a[0][j] * determinant(toList(deleteRowColumn(a, 0, j))));
        (sign = - sign);
    }
    return out;
}

//> cofactorMatrix([[1,2],[3,4]]) ==> [[4,-3],[-2,1]]
// sequence
fn cofactorMatrix(rows) {
    let a = toList(rows);
    let s = matrixShape(a);
    assert(s[0] == s[1]);
    return matrixMap(a, (i, j, x) => (if (i + j) % 2 == 0 { 1 } else { - 1 }) * determinant(toList(deleteRowColumn(a, i, j))));
}

//> solveLinear([[2,0],[0,4]],[6,8]) ==> Some([3,2])
fn solveLinear(rows, b) {
    let Some(inv) = matrixInverse(rows) else {
        return None();
    }
    return Some(toList(matvec(inv, b)));
}

//> toeplitz([1,2,3],[1,4]) ==> [[1,4],[2,1],[3,2]]
// sequence
fn toeplitz(col, row) {
    let c = toList(col);
    let r = toList(row);
    assert(len(c) > 0 and len(r) > 0 and c[0] == r[0]);
    return mapIndexed(c, (i, x) => toList(mapIndexed(r, (j, y) => if i >= j { c[i - j] } else { r[j - i] })));
}

//> circulant([1,2,3]) ==> [[1,2,3],[3,1,2],[2,3,1]]
// sequence
fn circulant(xs) {
    let a = toList(xs);
    return map(range(0, len(a)), (i) => toList(rotateRight(a, i)));
}

//> vandermonde([2,3],3) ==> [[1,2,4],[1,3,9]]
// sequence
fn vandermonde(xs, n) {
    assert(n >= 0 and n % 1 == 0);
    return map(xs, (x) => toList(map(range(0, n), (p) => x ** p)));
}
