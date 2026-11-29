//> deltaEncode([5,8,7]) ==> [5,3,-1]
// sequence
fn deltaEncode(xs) {
    mut last = 0;
    fn emit(x) {
        let d = x - last;
        (last = x);
        return d;
    }
    return map(xs, emit);
}

//> deltaOfDelta([2,5,9,14]) ==> [2,3,1,1]
// sequence
fn deltaOfDelta(xs) {
    let a = toList(deltaEncode(xs));
    if len(a) < 2 {
        return a;
    }
    return prepend(toList(deltaEncode(toList(skip(a, 1)))), a[0]);
}

//> undoDeltaOfDelta([2,3,1,1]) ==> [2,5,9,14]
// sequence
fn undoDeltaOfDelta(xs) {
    let a = toList(xs);
    if len(a) == 0 {
        return [];
    }
    return cumulativeSum(toList(prepend(toList(cumulativeSum(toList(skip(a, 1)))), a[0])));
}

//> packBits([true,false,true]) ==> [160]
// sequence
fn packBits(bits) {
    fn emit(row) {
        mut b = 0;
        for x in padEnd(row, 8, false) {
            (b = 2 * b + (if x { 1 } else { 0 }));
        }
        return b;
    }
    return map(chunk(bits, 8), emit);
}

//> unpackBits([160],3) ==> [true,false,true]
// sequence
fn unpackBits(bytes, n) {
    let a = toList(bytes);
    assert(n >= 0 and n % 1 == 0 and n <= len(a) * 8);
    mut out = [];
    for b in a {
        assert(b >= 0 and b <= 255 and b % 1 == 0);
        for i in range_iter(0, 8) {
            (out = toList(concat(out, [bit_and(shr(int(b), int(7 - i)), int(1)) != 0])));
        }
    }
    return take(out, n);
}

//> toBaseDigits([0,10,31],16) ==> [[0],[10],[1,15]]
// sequence
fn toBaseDigits(xs, base) {
    assert(base >= 2 and base % 1 == 0);
    fn emit(x) {
        assert(x >= 0 and x % 1 == 0);
        mut v = x;
        mut digits = [];
        while v > 0 {
            (digits = toList(concat(digits, [v % base])));
            (v = int(v / base));
        }
        return if len(digits) == 0 { [0] } else { toList(reverse(digits)) };
    }
    return map(xs, emit);
}

//> fromBaseDigits([[0],[10],[1,15]],16) ==> [0,10,31]
// sequence
fn fromBaseDigits(rows, base) {
    assert(base >= 2 and base % 1 == 0);
    fn emit(r) {
        mut v = 0;
        for d in r {
            assert(d >= 0 and d < base and d % 1 == 0);
            (v = v * base + d);
        }
        return v;
    }
    return map(rows, emit);
}

//> encodeVarints([1,128,300]) ==> [1,128,1,172,2]
// sequence
fn encodeVarints(xs) {
    fn emit(x) {
        mut out = [];
        assert(x >= 0 and x % 1 == 0);
        mut v = int(x);
        while v >= 128 {
            (out = toList(concat(out, [128 + v % 128])));
            (v = shr(v, int(7)));
        }
        (out = toList(concat(out, [v])));
        return out;
    }
    return flat_map(xs, emit);
}

//> decodeVarints([1,128,1,172,2]) ==> [1,128,300]
// sequence
fn decodeVarints(bytes) {
    mut out = [];
    mut shift = 0;
    mut v = int(0);
    for b in bytes {
        assert(b >= 0 and b <= 255 and b % 1 == 0 and shift <= 56);
        (v = bit_or(v, shl(int(b % 128), int(shift))));
        if b >= 128 {
            (shift += 7);
        } else {
            (out = toList(concat(out, [v])));
            (shift = 0);
            (v = int(0));
        }
    }
    assert(shift == 0);
    return out;
}

//> zigzagEncode([0,-1,1,-2]) ==> [0,1,2,3]
// sequence
fn zigzagEncode(xs) {
    return map(xs, (x) => if x >= 0 { 2 * int(x) } else { - 2 * int(x) - 1 });
}

//> zigzagDecode([0,1,2,3]) ==> [0,-1,1,-2]
// sequence
fn zigzagDecode(xs) {
    fn emit(x) {
        assert(x >= 0 and x % 1 == 0);
        let k = int(x / 2);
        return if x % 2 == 0 { k } else { - k - 1 };
    }
    return map(xs, emit);
}

//> grayEncode([0,1,2,3]) ==> [0,1,3,2]
// sequence
fn grayEncode(xs) {
    fn emit(x) {
        assert(x >= 0 and x % 1 == 0);
        return bit_xor(int(x), shr(int(x), int(1)));
    }
    return map(xs, emit);
}

//> grayDecode([0,1,3,2]) ==> [0,1,2,3]
// sequence
fn grayDecode(xs) {
    fn emit(x) {
        assert(x >= 0 and x % 1 == 0);
        mut g = int(x);
        mut v = int(0);
        while g > 0 {
            (v = bit_xor(v, g));
            (g = shr(g, int(1)));
        }
        return v;
    }
    return map(xs, emit);
}

//> packNibbles([10,11,1,2]) ==> [171,18]
// sequence
fn packNibbles(xs) {
    let a = toList(xs);
    assert(len(a) % 2 == 0 and all(a, (x) => x >= 0 and x < 16 and x % 1 == 0));
    return map(chunk(a, 2), (p) => 16 * p[0] + p[1]);
}

//> unpackNibbles([171,18]) ==> [10,11,1,2]
// sequence
fn unpackNibbles(xs) {
    fn emit(x) {
        assert(x >= 0 and x < 256 and x % 1 == 0);
        return [int(x / 16), x % 16];
    }
    return flat_map(xs, emit);
}

//> packWordsLE([258,513],2) ==> [2,1,1,2]
// sequence
fn packWordsLE(xs, width) {
    assert(width >= 1 and width <= 8 and width % 1 == 0);
    fn emit(x) {
        mut out = [];
        assert(x >= 0 and x % 1 == 0);
        mut v = int(x);
        for i in range_iter(0, width) {
            (out = toList(concat(out, [v % 256])));
            (v = shr(v, int(8)));
        }
        assert(v == 0);
        return out;
    }
    return flat_map(xs, emit);
}

//> unpackWordsLE([2,1,1,2],2) ==> [258,513]
// sequence
fn unpackWordsLE(xs, width) {
    let a = toList(xs);
    assert(width >= 1 and width <= 8 and width % 1 == 0 and len(a) % width == 0 and all(a, (x) => x >= 0 and x < 256 and x % 1 == 0));
    return map(chunk(a, width), (p) => fold(reverse(p), int(0), (v, b) => v * int(256) + int(b)));
}

//> fletcher16([1,2,3]) ==> 2566
fn fletcher16(xs) {
    mut a = 0;
    mut b = 0;
    for x in xs {
        assert(x >= 0 and x < 256 and x % 1 == 0);
        (a = (a + x) % 255);
        (b = (b + a) % 255);
    }
    return b * 256 + a;
}

//> adler32([1,2,3]) ==> 851975
fn adler32(xs) {
    mut a = 1;
    mut b = 0;
    for x in xs {
        assert(x >= 0 and x < 256 and x % 1 == 0);
        (a = (a + x) % 65521);
        (b = (b + a) % 65521);
    }
    return b * 65536 + a;
}

//> crc32([49,50,51,52,53,54,55,56,57]) ==> 3421780262
fn crc32(xs) {
    mut c = int(4294967295);
    for b in xs {
        assert(b >= 0 and b < 256 and b % 1 == 0);
        (c = bit_xor(c, int(b)));
        for i in range_iter(0, 8) {
            let low = bit_and(c, int(1));
            (c = shr(c, int(1)));
            if low != 0 {
                (c = bit_xor(c, int(3988292384)));
            }
        }
    }
    return bit_xor(c, int(4294967295));
}

//> moveToFront(['b','a','b'],['a','b']) ==> [1,1,1]
// sequence
fn moveToFront(xs, alphabet) {
    mut keys = toList(alphabet);
    assert(isUnique(keys));
    mut out = [];
    for x in xs {
        let Some(i) = indexOf(keys, x) else {
            assert(false);
            return [];
        }
        (out = toList(concat(out, [i])));
        (keys = toList(moveAt(keys, i, 0)));
    }
    return out;
}

//> undoMoveToFront([1,1,1],['a','b']) ==> ['b','a','b']
// sequence
fn undoMoveToFront(indices, alphabet) {
    mut keys = toList(alphabet);
    assert(isUnique(keys));
    fn emit(i) {
        mut out = [];
        (out = toList(concat(out, [keys[i]])));
        (keys = toList(moveAt(keys, i, 0)));
        return out;
    }
    return flat_map(indices, emit);
}

//> burrowsWheeler(['b','a','a']) ==> (['b','a','a'],2)
fn burrowsWheeler(xs) {
    let a = toList(xs);
    if len(a) == 0 {
        return ([], 0);
    }
    let rows = toList(orderBy(rotations(a), (x) => x));
    let Some(i) = indexOf(rows, a) else {
        return ([], 0);
    }
    return (toList(map(rows, (r) => r[len(r) - 1])), i);
}

//> inverseBurrowsWheeler(['b','a','a'],2) ==> ['b','a','a']
// sequence
fn inverseBurrowsWheeler(lastColumn, index) {
    let a = toList(lastColumn);
    if len(a) == 0 {
        assert(index == 0);
        return [];
    }
    mut rows = toList(tile([[]], len(a)));
    for i in range_iter(0, len(a)) {
        (rows = toList(orderBy(zipWith(a, rows, (x, r) => toList(prepend(r, x))), (r) => r)));
    }
    return rows[index];
}

//> frontCode([[1,2,3],[1,2,8],[9]]) ==> [(0,[1,2,3]),(2,[8]),(0,[9])]
// sequence
fn frontCode(rows) {
    mut prev = [];
    fn emit(row) {
        mut out = [];
        let n = len(toList(commonPrefix(prev, row)));
        (out = toList(concat(out, [(n, toList(skip(row, n)))])));
        (prev = row);
        return out;
    }
    return flat_map(rows, emit);
}

//> undoFrontCode([(0,[1,2]),(1,[9])]) ==> [[1,2],[1,9]]
// sequence
fn undoFrontCode(xs) {
    mut prev = [];
    fn emit(p) {
        assert(p[0] <= len(prev));
        (prev = toList(concat(take(prev, p[0]), p[1])));
        return prev;
    }
    return map(xs, emit);
}

//> dictionaryEncodeRows([['x','y'],['x']]) ==> (['x','y'],[[0,1],[0]])
fn dictionaryEncodeRows(rows) {
    let a = toList(rows);
    let (dict, codes) = factorize(toList(flatten(a)));
    return (dict, toList(splitByLengths(codes, toList(map(a, len)))));
}

//> dictionaryDecodeRows(['x','y'],[[0,1],[0]]) ==> [['x','y'],['x']]
// sequence
fn dictionaryDecodeRows(dict, rows) {
    let a = toList(dict);
    return map(toList(rows), (r) => toList(gather(a, r)));
}
