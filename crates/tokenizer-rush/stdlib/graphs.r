//> vertices([(1,2),(1,3),(2,1)]) ==> [1,2,3]
// sequence
fn vertices(edges) {
    mut out = [];
    for e in edges {
        (out = toList(union(out, [e[0], e[1]])));
    }
    return out;
}

//> successors([(1,2),(1,3),(1,2)],1) ==> [2,3]
// sequence
fn successors(edges, v) {
    mut out = [];
    for e in edges {
        if e[0] == v {
            (out = toList(concat(out, [e[1]])));
        }
    }
    return distinct(out);
}

//> predecessors([(1,3),(2,3)],3) ==> [1,2]
// sequence
fn predecessors(edges, v) {
    mut out = [];
    for e in edges {
        if e[1] == v {
            (out = toList(concat(out, [e[0]])));
        }
    }
    return distinct(out);
}

//> reverseEdges([(1,2),(3,1)]) ==> [(2,1),(1,3)]
// sequence
fn reverseEdges(edges) {
    return map(toList(edges), (e) => (e[1], e[0]));
}

//> undirectedEdges([(1,2),(1,1)]) ==> [(1,2),(1,1),(2,1)]
// sequence
fn undirectedEdges(edges) {
    let a = toList(edges);
    return toList(union(a, toList(reverseEdges(a))));
}

//> adjacencyList([(1,2),(1,3)]) ==> [(1,[2,3]),(2,[]),(3,[])]
// sequence
fn adjacencyList(edges) {
    let a = toList(edges);
    return map(vertices(a), (v) => (v, toList(successors(a, v))));
}

//> fromAdjacency([(1,[2,3]),(2,[])]) ==> [(1,2),(1,3)]
// sequence
fn fromAdjacency(rows) {
    fn emit(p) {
        mut out = [];
        for v in p[1] {
            (out = toList(concat(out, [(p[0], v)])));
        }
        return out;
    }
    return flat_map(rows, emit);
}

//> adjacencyMatrix([(1,2),(1,2)],[1,2]) ==> [[0,2],[0,0]]
// sequence
fn adjacencyMatrix(edges, labels) {
    let a = toList(labels);
    assert(isUnique(a));
    let es = toList(edges);
    assert(isSubset(toList(vertices(es)), a));
    return map(a, (x) => toList(map(a, (y) => occurrences(es, (x, y)))));
}

//> fromAdjacencyMatrix([[0,2],[0,0]],['a','b']) ==> [('a','b'),('a','b')]
// sequence
fn fromAdjacencyMatrix(rows, labels) {
    let a = toList(labels);
    let m = toList(rows);
    assert(matrixShape(m) == (len(a), len(a)));
    fn emit(i) {
        mut out = [];
        for j in range_iter(0, len(a)) {
            (out = toList(concat(out, toList(repeatEach([(a[i], a[j])], m[i][j])))));
        }
        return out;
    }
    return flat_map(range_iter(0, len(a)), emit);
}

//> incidenceMatrix([(1,2),(2,3)],[1,2,3]) ==> [[-1,0],[1,-1],[0,1]]
// sequence
fn incidenceMatrix(edges, labels) {
    let a = toList(labels);
    let es = toList(edges);
    assert(isSubset(toList(vertices(es)), a));
    return map(a, (v) => toList(map(es, (e) => (if e[1] == v { 1 } else { 0 }) - (if e[0] == v { 1 } else { 0 }))));
}

//> degreeTable([(1,2),(1,2),(2,3)]) ==> [(1,0,2),(2,2,1),(3,1,0)]
// sequence
fn degreeTable(edges) {
    let a = toList(edges);
    return map(vertices(a), (v) => (v, count(a, (e) => e[1] == v), count(a, (e) => e[0] == v)));
}

//> graphSources([(1,3),(2,3)]) ==> [1,2]
// sequence
fn graphSources(edges) {
    return map(filter(degreeTable(edges), (p) => p[1] == 0), (p) => p[0]);
}

//> graphSinks([(1,3),(2,3)]) ==> [3]
// sequence
fn graphSinks(edges) {
    return map(filter(degreeTable(edges), (p) => p[2] == 0), (p) => p[0]);
}

//> inducedSubgraph([(1,2),(2,3),(3,1)],[1,3]) ==> [(3,1)]
// sequence
fn inducedSubgraph(edges, labels) {
    let a = toList(labels);
    return filter(toList(edges), (e) => indexOf(a, e[0]) != None() and indexOf(a, e[1]) != None());
}

//> breadthFirst([(1,2),(1,3),(2,4)],1) ==> [1,2,3,4]
// sequence
fn breadthFirst(edges, start) {
    let a = toList(edges);
    mut queue = [start];
    mut i = 0;
    while i < len(queue) {
        let v = queue[i];
        (i += 1);
        (queue = toList(union(queue, toList(successors(a, v)))));
    }
    return queue;
}

//> depthFirst([(1,2),(1,3),(2,4)],1) ==> [1,2,4,3]
// sequence
fn depthFirst(edges, start) {
    let a = toList(edges);
    mut stack = [start];
    mut out = [];
    while len(stack) > 0 {
        let v = stack[len(stack) - 1];
        (stack = toList(skipLast(stack, 1)));
        if indexOf(out, v) == None() {
            (out = toList(concat(out, [v])));
            (stack = toList(concat(stack, toList(reverse(toList(successors(a, v)))))));
        }
    }
    return out;
}

//> bfsLayers([(1,2),(1,3),(2,4)],1) ==> [[1],[2,3],[4]]
// sequence
fn bfsLayers(edges, start) {
    let a = toList(edges);
    mut level = [start];
    mut seen = [start];
    mut out = [];
    while len(level) > 0 {
        (out = toList(concat(out, [level])));
        (level = toList(except(toList(flatten(toList(map(level, (v) => toList(successors(a, v)))))), seen)));
        (seen = toList(concat(seen, level)));
    }
    return out;
}

//> shortestPath([(1,2),(2,4),(1,4)],1,4) ==> Some([1,4])
fn shortestPath(edges, start, end) {
    let a = toList(edges);
    mut paths = [[start]];
    mut seen = [start];
    mut i = 0;
    while i < len(paths) {
        let p = paths[i];
        (i += 1);
        let tail = p[len(p) - 1];
        if tail == end {
            return Some(p);
        }
        for v in successors(a, tail) {
            if indexOf(seen, v) == None() {
                (seen = toList(concat(seen, [v])));
                (paths = toList(concat(paths, [toList(append(p, v))])));
            }
        }
    }
    return None();
}

//> allSimplePaths([(1,2),(2,3),(1,3)],1,3) ==> [[1,2,3],[1,3]]
// sequence
fn allSimplePaths(edges, start, end) {
    let a = toList(edges);
    mut out = [];
    mut stack = [[start]];
    while len(stack) > 0 {
        let p = stack[len(stack) - 1];
        (stack = toList(skipLast(stack, 1)));
        let v = p[len(p) - 1];
        if v == end {
            (out = toList(concat(out, [p])));
        } else {
            for u in reverse(toList(successors(a, v))) {
                if indexOf(p, u) == None() {
                    (stack = toList(concat(stack, [toList(append(p, u))])));
                }
            }
        }
    }
    return out;
}

//> connectedComponents([(1,2),(3,4),(5,5)]) ==> [[1,2],[3,4],[5]]
// sequence
fn connectedComponents(edges) {
    let a = toList(undirectedEdges(edges));
    mut pending = toList(vertices(a));
    mut out = [];
    while len(pending) > 0 {
        let c = toList(breadthFirst(a, pending[0]));
        (out = toList(concat(out, [c])));
        (pending = toList(except(pending, c)));
    }
    return out;
}

//> strongComponents([(1,2),(2,1),(2,3)]) ==> [[1,2],[3]]
// sequence
fn strongComponents(edges) {
    let a = toList(edges);
    let rev = toList(reverseEdges(a));
    mut pending = toList(vertices(a));
    mut out = [];
    while len(pending) > 0 {
        let v = pending[0];
        let c = toList(intersect(toList(breadthFirst(a, v)), toList(breadthFirst(rev, v))));
        (out = toList(concat(out, [c])));
        (pending = toList(except(pending, c)));
    }
    return out;
}

//> topologicalOrder([(1,3),(2,3)]) ==> Some([1,2,3])
fn topologicalOrder(edges) {
    let a = toList(edges);
    mut todo = toList(vertices(a));
    mut out = [];
    while len(todo) > 0 {
        let ready = toList(filter(todo, (v) => isDisjoint(toList(predecessors(a, v)), todo)));
        if len(ready) == 0 {
            return None();
        }
        (out = toList(concat(out, ready)));
        (todo = toList(except(todo, ready)));
    }
    return Some(out);
}

//> transitiveClosure([(1,2),(2,3)]) ==> [(1,2),(1,3),(2,3)]
// sequence
fn transitiveClosure(edges) {
    let a = toList(edges);
    fn emit(v) {
        mut out = [];
        mut reachable = [];
        for w in successors(a, v) {
            (reachable = toList(union(reachable, toList(breadthFirst(a, w)))));
        }
        for w in reachable {
            (out = toList(concat(out, [(v, w)])));
        }
        return out;
    }
    return flat_map(vertices(a), emit);
}

//> transitiveReduction([(1,2),(2,3),(1,3)]) ==> [(1,2),(2,3)]
// sequence
fn transitiveReduction(edges) {
    let a = toList(distinct(toList(edges)));
    assert(topologicalOrder(a) != None());
    fn emit(edge) {
        mut out = [];
        let rest = toList(except(a, [edge]));
        if shortestPath(rest, edge[0], edge[1]) == None() {
            (out = toList(concat(out, [edge])));
        }
        return out;
    }
    return flat_map(a, emit);
}

//> condensationGraph([(1,2),(2,1),(2,3)]) ==> ([[1,2],[3]],[(0,1)])
fn condensationGraph(edges) {
    let a = toList(edges);
    let components = toList(strongComponents(a));
    mut out = [];
    for i in range_iter(0, len(components)) {
        for j in range_iter(0, len(components)) {
            if i != j and any(a, (e) => indexOf(components[i], e[0]) != None() and indexOf(components[j], e[1]) != None()) {
                (out = toList(concat(out, [(i, j)])));
            }
        }
    }
    return (components, out);
}

//> graphDistances([(1,2),(2,3)],1) ==> [(1,0),(2,1),(3,2)]
// sequence
fn graphDistances(edges, start) {
    let levels = toList(bfsLayers(edges, start));
    return flatten(toList(mapIndexed(levels, (i, vs) => toList(map(vs, (v) => (v, i))))));
}

//> graphDiameter([(1,2),(2,3)]) ==> Some(2)
fn graphDiameter(edges) {
    let a = toList(undirectedEdges(edges));
    let vs = toList(vertices(a));
    if len(vs) == 0 {
        return None();
    }
    mut d = 0;
    for v in vs {
        let levels = toList(bfsLayers(a, v));
        if count(flatten(levels)) != len(vs) {
            return None();
        }
        if len(levels) - 1 > d {
            (d = len(levels) - 1);
        }
    }
    return Some(d);
}

//> graphCenter([(1,2),(2,3)]) ==> [2]
// sequence
fn graphCenter(edges) {
    let a = toList(undirectedEdges(edges));
    let vs = toList(vertices(a));
    if len(vs) == 0 {
        return [];
    }
    if len(toList(breadthFirst(a, vs[0]))) != len(vs) {
        return [];
    }
    let pairs = toList(map(vs, (v) => (v, len(toList(bfsLayers(a, v))) - 1)));
    let Some(p) = minBy(pairs, (x) => x[1]) else {
        return [];
    }
    return map(filter(pairs, (x) => x[1] == p[1]), (x) => x[0]);
}

//> bridges([(1,2),(2,3),(3,1),(3,4)]) ==> [(3,4)]
// sequence
fn bridges(edges) {
    let es = toList(edges);
    fn emit(i) {
        mut out = [];
        let e = es[i];
        if shortestPath(toList(undirectedEdges(toList(removeAt(es, i)))), e[0], e[1]) == None() {
            (out = toList(concat(out, [e])));
        }
        return out;
    }
    return flat_map(range_iter(0, len(es)), emit);
}

//> triangles([(1,2),(2,3),(1,3)]) ==> [[1,2,3]]
// sequence
fn triangles(edges) {
    let a = toList(undirectedEdges(edges));
    return filter(combinations(toList(vertices(a)), 3), (p) => indexOf(a, (p[0], p[1])) != None() and indexOf(a, (p[1], p[2])) != None() and indexOf(a, (p[0], p[2])) != None());
}

//> bipartition([(1,2),(2,3)]) ==> Some(([1,3],[2]))
fn bipartition(edges) {
    let a = toList(undirectedEdges(edges));
    mut l = [];
    mut r = [];
    for c in connectedComponents(a) {
        let levels = toList(bfsLayers(a, c[0]));
        for i in range_iter(0, len(levels)) {
            if i % 2 == 0 {
                (l = toList(concat(l, levels[i])));
            } else {
                (r = toList(concat(r, levels[i])));
            }
        }
    }
    if len(toList(inducedSubgraph(a, l))) + len(toList(inducedSubgraph(a, r))) > 0 {
        return None();
    }
    return Some((l, r));
}

//> greedyColoring([(1,2),(2,3),(1,3)]) ==> [(1,0),(2,1),(3,2)]
// sequence
fn greedyColoring(edges) {
    let a = toList(undirectedEdges(edges));
    mut out = [];
    for v in vertices(a) {
        let ns = toList(successors(a, v));
        assert(indexOf(ns, v) == None());
        let used = toList(map(filter(out, (p) => indexOf(ns, p[0]) != None()), (p) => p[1]));
        mut color = 0;
        while indexOf(used, color) != None() {
            (color += 1);
        }
        (out = toList(concat(out, [(v, color)])));
    }
    return out;
}

//> minimumSpanningForest([(1,2,5),(2,3,1),(1,3,2)]) ==> [(2,3,1),(1,3,2)]
// sequence
fn minimumSpanningForest(edges) {
    let es = toList(orderBy(edges, (e) => e[2]));
    mut tree = [];
    fn emit(e) {
        mut out = [];
        if shortestPath(tree, e[0], e[1]) == None() {
            (out = toList(concat(out, [e])));
            (tree = toList(concat(tree, [(e[0], e[1]), (e[1], e[0])])));
        }
        return out;
    }
    return flat_map(es, emit);
}

//> lineGraph([(1,2),(2,3),(4,5)]) ==> [(0,1)]
// sequence
fn lineGraph(edges) {
    let a = toList(edges);
    fn emit(i) {
        mut out = [];
        for j in range_iter(i + 1, len(a)) {
            if ! isDisjoint([a[i][0], a[i][1]], [a[j][0], a[j][1]]) {
                (out = toList(concat(out, [(i, j)])));
            }
        }
        return out;
    }
    return flat_map(range_iter(0, len(a)), emit);
}

//> graphComplement([(1,2)],[1,2,3]) ==> [(1,3),(2,1),(2,3),(3,1),(3,2)]
// sequence
fn graphComplement(edges, labels) {
    let es = toList(edges);
    let vs = toList(distinct(toList(labels)));
    return toList(except(toList(filter(cartesian(vs, vs), (p) => p[0] != p[1])), es));
}
