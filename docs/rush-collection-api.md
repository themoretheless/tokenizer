# Операции над коллекциями Rush

В конвейере источник занимает место первого аргумента. Например, `orders | orderBy(key)` и `orderBy(orders, key)` эквивалентны. Каталог включает 503 самостоятельные операции. Сортировка по ключу, соединение, срезы и базовые агрегаты описаны в [справочнике запросов](rush-collection-queries.md).

Если результат операции — поток элементов, в колонке результата показано его содержимое после `toList`. Это относится и к вызовам на списках. Вложенные списки (например, строки матрицы или содержимое окна) остаются самостоятельными значениями. Для сортировки, транспонирования и других алгоритмов, которым нужен доступ ко всему входу, буфер строится при переборе.

## Множества, объединение последовательностей и окна

`union`, `intersect` и `except` возвращают уникальные элементы в порядке первого появления. `concat` сохраняет повторы. `chunk` сохраняет последний неполный блок, а `window` возвращает только полные окна. По умолчанию шаг окна равен единице. Ширина и шаг должны быть положительными целыми числами. Все шесть операций возвращают повторно перебираемую последовательность, в том числе при вызове на списке. Чтение начинается при переборе. После `take(2)` потребитель получит максимум два результата. Вызов `toList` собирает результаты в список в пределах лимитов среды выполнения.

```rush
range_iter(0, 1000000000) | window(3) | take(2) | toList  // [[0, 1, 2], [1, 2, 3]]
```

`concat` и `union` переходят ко второму источнику после исчерпания первого. `intersect` читает правый источник до первого подтверждения совпадения и запоминает уже встреченные значения. Для выдачи элемента `except` должен подтвердить его отсутствие, поэтому правый источник должен закончиться. Поиск двух совпадений может потребовать больше двух элементов слева. При повторном переборе источники открываются заново.

| Операция | Вызов | Результат |
|---|---|---|
| `toList` | `toList(range_iter(0,3))` | `[0,1,2]` |
| `keys` | `keys({b:2,a:1})` | `['a','b']` |
| `values` | `values({b:2,a:1})` | `[1,2]` |
| `entries` | `entries({b:2,a:1})` | `[('a',1),('b',2)]` |
| `fromEntries` | `fromEntries([('x',1),('x',3)])` | `{x:3}` |
| `union` | `[2,1,2] \| union([2,3,3]) \| toList` | `[2,1,3]` |
| `intersect` | `[3,1,3,2] \| intersect([2,3,4]) \| toList` | `[3,2]` |
| `except` | `[3,1,3,2] \| except([2]) \| toList` | `[3,1]` |
| `concat` | `[2,1] \| concat([1,3]) \| toList` | `[2,1,1,3]` |
| `chunk` | `[1,2,3,4,5] \| chunk(2) \| toList` | `[[1,2],[3,4],[5]]` |
| `window` | `[1,2,3,4,5] \| window(3,2) \| toList` | `[[1,2,3],[3,4,5]]` |
| `pairwise` | `[1,2,3] \| pairwise` | `[(1,2),(2,3)]` |

## Последовательности

| Операция | Вызов | Результат |
|---|---|---|
| `unfold(seed, step)` | `unfold(0, x => if x < 3 {Some((x,x+1))} else {None()})` | `[0,1,2]` |
| `reverse(xs)` | `reverse([1,2,3])` | `[3,2,1]` |
| `append(xs, x)` | `append([1],2)` | `[1,2]` |
| `prepend(xs, x)` | `prepend([2],1)` | `[1,2]` |
| `slice(xs, start, end)` | `slice([0,1,2,3],1,3)` | `[1,2]` |
| `stride(xs, n)` | `stride([1,2,3,4,5],2)` | `[1,3,5]` |
| `enumerate(xs)` | `enumerate(['a','b'])` | `[(0,'a'),(1,'b')]` |
| `last(xs)` | `last([1,2])` | `Some(2)` |
| `single(xs)` | `single([7])` | `Some(7)` |
| `elementAt(xs, n)` | `elementAt(range_iter(1,9),2)` | `Some(3)` |
| `indexOf(xs, v)` | `indexOf([8,9,8],9)` | `Some(1)` |
| `lastIndexOf(xs, v)` | `lastIndexOf([8,9,8],8)` | `Some(2)` |
| `indicesOf(xs, v)` | `indicesOf([8,9,8],8)` | `[0,2]` |
| `insertAt(xs, n, v)` | `insertAt([1,3],1,2)` | `[1,2,3]` |
| `removeAt(xs, n)` | `removeAt([1,2,3],1)` | `[1,3]` |
| `replaceAt(xs, n, v)` | `replaceAt([1,2],0,8)` | `[8,2]` |
| `splice(xs, n, k, items)` | `splice([1,2,3],1,1,[8,9])` | `[1,8,9,3]` |
| `swapAt(xs, i, j)` | `swapAt([1,2,3],0,2)` | `[3,2,1]` |
| `moveAt(xs, from, to)` | `moveAt(['a','b','c'],0,2)` | `['b','c','a']` |
| `rotateLeft(xs, n)` | `rotateLeft([1,2,3],4)` | `[2,3,1]` |
| `rotateRight(xs, n)` | `rotateRight([1,2,3],1)` | `[3,1,2]` |
| `takeLast(xs, n)` | `takeLast([1,2,3],2)` | `[2,3]` |
| `skipLast(xs, n)` | `skipLast([1,2,3],2)` | `[1]` |
| `splitAt(xs, n)` | `splitAt([1,2,3],1)` | `([1],[2,3])` |
| `intersperse(xs, sep)` | `intersperse([1,2,3],0)` | `[1,0,2,0,3]` |
| `interleave(xs, ys)` | `interleave([1,2,3],[8,9])` | `[1,8,2,9,3]` |
| `unzip(xs)` | `unzip([(1,2),(3,4)])` | `([1,3],[2,4])` |
| `zipLongest(xs, ys, fill)` | `zipLongest([1,2],[3],0)` | `[(1,3),(2,0)]` |
| `zipWith(xs, ys, f)` | `zipWith([1,2],[3,4],(x,y)=>x+y)` | `[4,6]` |
| `cartesian(xs, ys)` | `cartesian([1,2],['a','b'])` | `[(1,'a'),(1,'b'),(2,'a'),(2,'b')]` |
| `flatten(xs)` | `flatten([[1,2],[],[3]])` | `[1,2,3]` |
| `repeatEach(xs, n)` | `repeatEach(['a','b'],2)` | `['a','a','b','b']` |
| `tile(xs, n)` | `tile([1,2],2)` | `[1,2,1,2]` |
| `padStart(xs, n, fill)` | `padStart([2],3,0)` | `[0,0,2]` |
| `padEnd(xs, n, fill)` | `padEnd([2],3,0)` | `[2,0,0]` |
| `padCenter(xs, n, fill)` | `padCenter([2],4,0)` | `[0,2,0,0]` |
| `truncate(xs, n, marker)` | `truncate([1,2,3,4],3,0)` | `[1,2,0]` |
| `defaultIfEmpty(xs, v)` | `defaultIfEmpty([],8)` | `[8]` |
| `startsWithSequence(xs, prefix)` | `startsWithSequence([1,2,3],[1,2])` | `true` |
| `endsWithSequence(xs, suffix)` | `endsWithSequence([1,2,3],[2,3])` | `true` |
| `sequenceEqual(xs, ys)` | `sequenceEqual([1,2],range_iter(1,3))` | `true` |
| `isSubsequence(xs, pattern)` | `isSubsequence([1,2,3,4],[1,3,4])` | `true` |
| `findSlice(xs, pattern)` | `findSlice([1,2,3,2],[2,3])` | `Some(1)` |
| `commonPrefix(xs, ys)` | `commonPrefix([1,2,3],[1,2,8])` | `[1,2]` |
| `commonSuffix(xs, ys)` | `commonSuffix([3,2,1],[8,2,1])` | `[2,1]` |
| `prefixes(xs)` | `prefixes([1,2])` | `[[],[1],[1,2]]` |
| `suffixes(xs)` | `suffixes([1,2])` | `[[1,2],[2],[]]` |
| `subarrays(xs)` | `subarrays([1,2])` | `[[1],[1,2],[2]]` |
| `gather(xs, indices)` | `gather(['a','b','c'],[2,0,2])` | `['c','a','c']` |
| `scatter(xs, indices, values)` | `scatter([0,0,0],[2,0],[5,6])` | `[6,0,5]` |
| `compress(xs, mask)` | `compress([1,2,3],[true,false,true])` | `[1,3]` |
| `expandMask(xs, mask, fill)` | `expandMask([5,6],[true,false,true],0)` | `[5,0,6]` |
| `partition(xs, f)` | `partition([1,2,3],x=>x>1)` | `([2,3],[1])` |
| `spanWhile(xs, f)` | `spanWhile([1,2,0,3],x=>x>0)` | `([1,2],[0,3])` |
| `splitOn(xs, sep)` | `splitOn([0,1,0,0,2],0)` | `[[],[1],[],[2]]` |
| `splitWhen(xs, f)` | `splitWhen([1,2,4,1],(a,b)=>b<a)` | `[[1,2,4],[1]]` |
| `dedupAdjacent(xs)` | `dedupAdjacent([1,1,2,1,1])` | `[1,2,1]` |
| `runLengths(xs)` | `runLengths(['a','a','b'])` | `[('a',2),('b',1)]` |
| `decodeRuns(xs)` | `decodeRuns([('a',2),('b',1)])` | `['a','a','b']` |
| `groupAdjacent(xs, key)` | `groupAdjacent([1,3,2,4,5],x=>x%2)` | `[[1,3],[2,4],[5]]` |
| `mapIndexed(xs, f)` | `mapIndexed([5,6],(i,x)=>i+x)` | `[5,7]` |
| `foldRight(xs, seed, f)` | `foldRight([1,2,3],0,(x,a)=>x-a)` | `2` |
| `reduce(xs, f)` | `reduce([2,3,4],(a,x)=>a*x)` | `Some(24)` |
| `scan(xs, seed, f)` | `scan([2,3],1,(a,x)=>a*x)` | `[1,2,6]` |
| `scanRight(xs, seed, f)` | `scanRight([1,2,3],0,(x,a)=>x+a)` | `[6,5,3,0]` |
| `mapAccum(xs, seed, f)` | `mapAccum([2,3],0,(a,x)=>(a+x,a))` | `(5,[0,2])` |
| `choose(xs, f)` | `choose([1,2,3],x=>if x>1 {Some(x*2)} else {None()})` | `[4,6]` |
| `partitionResults(xs)` | `partitionResults([Ok(2),Err('x'),Ok(3)])` | `([2,3],['x'])` |
| `sequenceOptions(xs)` | `sequenceOptions([Some(1),Some(2)])` | `Some([1,2])` |
| `sequenceResults(xs)` | `sequenceResults([Ok(1),Err('x'),Ok(2)])` | `Err('x')` |
| `forEach(xs, f)` | `forEach([1,2],x=>x+1)` | `null` |

## Множества и мультимножества

| Операция | Вызов | Результат |
|---|---|---|
| `symmetricDifference(xs, ys)` | `symmetricDifference([3,2,2],[2,1])` | `[3,1]` |
| `isSubset(xs, ys)` | `isSubset([2,2],[1,2])` | `true` |
| `isDisjoint(xs, ys)` | `isDisjoint([1,2],[3,4])` | `true` |
| `setEqual(xs, ys)` | `setEqual([1,2,1],[2,1])` | `true` |
| `powerSet(xs)` | `powerSet([1,2])` | `[[],[1],[2],[1,2]]` |
| `occurrences(xs, v)` | `occurrences([1,2,1],1)` | `2` |
| `frequencies(xs)` | `frequencies(['a','b','a'])` | `[('a',2),('b',1)]` |
| `duplicates(xs)` | `duplicates([1,2,1,3,2])` | `[1,2]` |
| `singletons(xs)` | `singletons([1,2,2,3])` | `[1,3]` |
| `isUnique(xs)` | `isUnique([1,2,1])` | `false` |
| `multisetUnion(xs, ys)` | `multisetUnion([1,1,2],[1,2,2])` | `[1,1,2,2]` |
| `multisetIntersect(xs, ys)` | `multisetIntersect([1,1,1,2],[1,1,3])` | `[1,1]` |
| `multisetSubtract(xs, ys)` | `multisetSubtract([2,1,2,1],[2])` | `[1,2,1]` |
| `multisetEqual(xs, ys)` | `multisetEqual([1,1,2],[2,1,1])` | `true` |
| `jaccardSimilarity(xs, ys)` | `jaccardSimilarity([1,2,3],[2,3,4])` | `0.5` |
| `diceSimilarity(xs, ys)` | `diceSimilarity([1,2],[2,3])` | `0.5` |
| `overlapCoefficient(xs, ys)` | `overlapCoefficient([1,2],[1,2,3])` | `1` |
| `setPartitions(xs)` | `setPartitions([1,2])` | `[[[1,2]],[[1],[2]]]` |
| `membershipMask(xs, ys)` | `membershipMask([1,2,3],[3,1])` | `[true,false,true]` |
| `factorize(xs)` | `factorize(['b','a','b'])` | `(['b','a'],[0,1,0])` |
| `oneHot(xs, labels)` | `oneHot(['b','a'],['a','b'])` | `[[0,1],[1,0]]` |
| `allEqual(xs)` | `allEqual([3,3,3])` | `true` |
| `majority(xs)` | `majority(['a','b','a'])` | `Some('a')` |
| `modes(xs)` | `modes([2,3,2,3,1])` | `[2,3]` |
| `topFrequent(xs, n)` | `topFrequent([1,2,1,3,2,1],2)` | `[(1,3),(2,2)]` |
| `unionAll(sets)` | `unionAll([[2,1],[1,3],[]])` | `[2,1,3]` |
| `intersectAll(sets)` | `intersectAll([[2,1,3],[1,2],[2,4]])` | `[2]` |
| `invertedIndex(rows)` | `invertedIndex([['a','b'],['b']])` | `[('a',[0]),('b',[0,1])]` |

## Порядок элементов

| Операция | Вызов | Результат |
|---|---|---|
| `argsort(xs)` | `argsort([8,1,3,1])` | `[1,3,2,0]` |
| `inversePermutation(xs)` | `inversePermutation([2,0,1])` | `[1,2,0]` |
| `composePermutations(xs, ys)` | `composePermutations([2,0,1],[1,0,2])` | `[0,2,1]` |
| `permutationCycles(xs)` | `permutationCycles([1,0,2])` | `[[0,1],[2]]` |
| `permutationParity(xs)` | `permutationParity([1,0,2])` | `-1` |
| `ordinalRanks(xs)` | `ordinalRanks([9,2,2])` | `[3,1,2]` |
| `denseRanks(xs)` | `denseRanks([3,1,1,8])` | `[2,1,1,3]` |
| `competitionRanks(xs)` | `competitionRanks([3,1,1,8])` | `[3,1,1,4]` |
| `averageRanks(xs)` | `averageRanks([3,1,1])` | `[3,1.5,1.5]` |
| `isSorted(xs)` | `isSorted([1,1,3])` | `true` |
| `lowerBound(xs, x)` | `lowerBound([1,2,2,5],2)` | `1` |
| `upperBound(xs, x)` | `upperBound([1,2,2,5],2)` | `3` |
| `binarySearch(xs, x)` | `binarySearch([1,2,2,5],2)` | `Some(1)` |
| `equalRange(xs, x)` | `equalRange([1,2,2,5],2)` | `(1,3)` |
| `insertSorted(xs, x)` | `insertSorted([1,4],2)` | `[1,2,4]` |
| `mergeSorted(xs, ys)` | `mergeSorted([1,3],[2,3])` | `[1,2,3,3]` |
| `nthSmallest(xs, n)` | `nthSmallest([8,3,2],1)` | `Some(3)` |
| `nLargest(xs, n)` | `nLargest([2,4,1,3],2)` | `[4,3]` |
| `inversionCount(xs)` | `inversionCount([3,1,2])` | `2` |
| `nextPermutation(xs)` | `nextPermutation([1,3,2])` | `Some([2,1,3])` |
| `permutations(xs)` | `permutations([2,1])` | `[[1,2],[2,1]]` |
| `combinations(xs, k)` | `combinations([1,2,3],2)` | `[[1,2],[1,3],[2,3]]` |
| `combinationsWithReplacement(xs, k)` | `combinationsWithReplacement([1,2],2)` | `[[1,1],[1,2],[2,2]]` |
| `cartesianProduct(axes)` | `cartesianProduct([[1,2],[3]])` | `[[1,3],[2,3]]` |
| `rotations(xs)` | `rotations([1,2,3])` | `[[1,2,3],[2,3,1],[3,1,2]]` |
| `isRotation(xs, ys)` | `isRotation([1,2,3],[2,3,1])` | `true` |
| `longestIncreasingSubsequence(xs)` | `longestIncreasingSubsequence([3,1,2,4])` | `[1,2,4]` |
| `sortSegment(xs, lo, hi)` | `sortSegment([9,3,1,2,8],1,4)` | `[9,1,2,3,8]` |
| `bucketize(xs, bounds)` | `bucketize([0,3,6],[2,5])` | `[[0],[3],[6]]` |

## Окна и серии

| Операция | Вызов | Результат |
|---|---|---|
| `rolling(xs, width, f)` | `rolling([1,2,3],2,sum)` | `[3,5]` |
| `expanding(xs, f)` | `expanding([2,4,6],sum)` | `[2,6,12]` |
| `chunkExact(xs, n)` | `chunkExact([1,2,3,4,5],2)` | `([[1,2],[3,4]],[5])` |
| `balancedChunks(xs, k)` | `balancedChunks([1,2,3,4,5],3)` | `[[1,2],[3,4],[5]]` |
| `roundRobinBuckets(xs, k)` | `roundRobinBuckets([1,2,3,4,5],2)` | `[[1,3,5],[2,4]]` |
| `circularWindows(xs, n)` | `circularWindows([1,2,3],2)` | `[[1,2],[2,3],[3,1]]` |
| `centeredWindows(xs, radius)` | `centeredWindows([1,2,3],1)` | `[[1,2],[1,2,3],[2,3]]` |
| `sessionWindows(times, gap)` | `sessionWindows([0,2,5,12,14],4)` | `[[0,2,5],[12,14]]` |
| `windowBounds(xs, width, step)` | `windowBounds([1,2,3,4,5],3,2)` | `[(0,3),(2,5)]` |
| `lag(xs, n, fill)` | `lag([1,2,3],1,0)` | `[0,1,2]` |
| `lead(xs, n, fill)` | `lead([1,2,3],1,0)` | `[2,3,0]` |
| `differences(xs)` | `differences([1,4,9])` | `[3,5]` |
| `lagDifferences(xs, lagSize)` | `lagDifferences([1,3,6,10],2)` | `[5,7]` |
| `ratios(xs)` | `ratios([2,6,3])` | `[3,0.5]` |
| `percentChanges(xs)` | `percentChanges([2,3,6])` | `[50,100]` |
| `cumulativeSum(xs)` | `cumulativeSum([2,3,4])` | `[2,5,9]` |
| `cumulativeProduct(xs)` | `cumulativeProduct([2,3,4])` | `[2,6,24]` |
| `runningMin(xs)` | `runningMin([3,4,1,2])` | `[3,3,1,1]` |
| `runningMax(xs)` | `runningMax([3,4,1,5])` | `[3,4,4,5]` |
| `runningMean(xs)` | `runningMean([2,4,6])` | `[2,3,4]` |
| `movingAverage(xs, n)` | `movingAverage([2,4,8],2)` | `[3,6]` |
| `exponentialMovingAverage(xs, alpha)` | `exponentialMovingAverage([2,6,8],0.5)` | `[2,4,6]` |
| `weightedMovingAverage(xs, weights)` | `weightedMovingAverage([2,6,10],[1,3])` | `[5,9]` |
| `medianFilter(xs, n)` | `medianFilter([1,99,2,3],3)` | `[2,3]` |
| `movingRange(xs, n)` | `movingRange([1,4,2,8],3)` | `[3,6]` |
| `hampelFilter(xs, radius, threshold)` | `hampelFilter([2,2,99,2,2],1,3)` | `[2,2,2,2,2]` |
| `convolve(xs, kernel)` | `convolve([1,2,3],[1,2])` | `[1,4,7,6]` |
| `crossCorrelation(xs, ys)` | `crossCorrelation([1,2],[2,1])` | `[1,4,4]` |
| `autocorrelation(xs, lagSize)` | `autocorrelation([1,2,3],1)` | `0` |
| `downsampleMean(xs, n)` | `downsampleMean([1,3,5,7,9],2)` | `[2,6,9]` |
| `upsampleZeros(xs, n)` | `upsampleZeros([2,3],3)` | `[2,0,0,3,0,0]` |
| `linearResample(xs, n)` | `linearResample([0,4],3)` | `[0,2,4]` |
| `zeroCrossings(xs)` | `zeroCrossings([-2,-1,3,-4])` | `[2,3]` |
| `localMaxima(xs)` | `localMaxima([0,3,1,4,2])` | `[1,3]` |
| `localMinima(xs)` | `localMinima([4,1,3,0,2])` | `[1,3]` |
| `drawdowns(xs)` | `drawdowns([10,8,12,9])` | `[0,2,0,3]` |
| `totalVariation(xs)` | `totalVariation([1,4,2])` | `5` |
| `trapezoid(xs, dx)` | `trapezoid([0,2,4],1)` | `4` |
| `cumulativeIntegral(xs, dx)` | `cumulativeIntegral([0,2,4],1)` | `[0,1,4]` |
| `gradient(xs, dx)` | `gradient([0,1,4],1)` | `[1,2,3]` |
| `forwardFill(xs, initial)` | `forwardFill([null,2,null,4],0)` | `[0,2,2,4]` |
| `backwardFill(xs, finalValue)` | `backwardFill([null,2,null],0)` | `[2,2,0]` |
| `interpolateMissing(xs)` | `interpolateMissing([0,null,null,6])` | `[0,2,4,6]` |

## Статистика

| Операция | Вызов | Результат |
|---|---|---|
| `product(xs)` | `product([1,2,3,4])` | `24` |
| `sumSquares(xs)` | `sumSquares([3,4])` | `25` |
| `sumAbsolute(xs)` | `sumAbsolute([-1,2,-3])` | `6` |
| `spread(xs)` | `spread([1,9,4])` | `8` |
| `midrange(xs)` | `midrange([1,2,9])` | `5` |
| `quantile(xs, p)` | `quantile([1,3,7,9],0.5)` | `5` |
| `quartiles(xs)` | `quartiles([0,2,4,6,8])` | `(2,4,6)` |
| `interquartileRange(xs)` | `interquartileRange([0,2,4,6,8])` | `4` |
| `fiveNumberSummary(xs)` | `fiveNumberSummary([0,2,4,6,8])` | `(0,2,4,6,8)` |
| `percentileRank(xs, x)` | `percentileRank([1,2,2,3],2)` | `0.5` |
| `empiricalCdf(xs)` | `empiricalCdf([1,1,2,4])` | `[(1,0.5),(2,0.75),(4,1)]` |
| `weightedMean(xs, weights)` | `weightedMean([2,6],[1,3])` | `5` |
| `weightedQuantile(xs, weights, p)` | `weightedQuantile([2,7],[1,3],0.5)` | `7` |
| `harmonicMean(xs)` | `harmonicMean([2,6])` | `3` |
| `quadraticMean(xs)` | `quadraticMean([3,3])` | `3` |
| `contraharmonicMean(xs)` | `contraharmonicMean([1,3])` | `2.5` |
| `powerMean(xs, p)` | `powerMean([1,3],1)` | `2` |
| `trimmedMean(xs, k)` | `trimmedMean([1,2,4,100],1)` | `3` |
| `winsorize(xs, p)` | `winsorize([0,2,4,6,8],0.25)` | `[2,2,4,6,6]` |
| `centralMoment(xs, p)` | `centralMoment([1,3],2)` | `1` |
| `rawMoment(xs, p)` | `rawMoment([1,3],2)` | `5` |
| `variance(xs)` | `variance([1,3])` | `1` |
| `sampleVariance(xs)` | `sampleVariance([1,3])` | `2` |
| `standardDeviation(xs)` | `standardDeviation([1,3])` | `1` |
| `standardError(xs)` | `standardError([1,3])` | `1` |
| `coefficientOfVariation(xs)` | `coefficientOfVariation([1,3])` | `0.5` |
| `skewness(xs)` | `skewness([1,2,3])` | `0` |
| `excessKurtosis(xs)` | `excessKurtosis([1,3])` | `-2` |
| `medianAbsoluteDeviation(xs)` | `medianAbsoluteDeviation([1,2,3])` | `1` |
| `meanAbsoluteDeviation(xs)` | `meanAbsoluteDeviation([1,3])` | `1` |
| `tukeyFences(xs, k)` | `tukeyFences([0,1,2,3,4],1.5)` | `(-2,6)` |
| `outlierIndices(xs, k)` | `outlierIndices([1,2,2,3,99],1.5)` | `[4]` |
| `center(xs)` | `center([1,2,3])` | `[-1,0,1]` |
| `standardize(xs)` | `standardize([1,3])` | `[-1,1]` |
| `rescale(xs, lo, hi)` | `rescale([2,4,6],0,1)` | `[0,0.5,1]` |
| `normalizeWeights(xs)` | `normalizeWeights([1,1,2])` | `[0.25,0.25,0.5]` |
| `histogram(xs, bounds)` | `histogram([0,1,3,5],[2,4])` | `[2,1,1]` |
| `cumulativeHistogram(xs, bounds)` | `cumulativeHistogram([0,1,3,5],[2,4])` | `[2,3,4]` |
| `covariance(xs, ys)` | `covariance([1,3],[2,6])` | `2` |
| `correlation(xs, ys)` | `correlation([1,3],[2,6])` | `1` |
| `spearmanCorrelation(xs, ys)` | `spearmanCorrelation([1,2,3],[6,4,2])` | `-1` |
| `kendallTau(xs, ys)` | `kendallTau([1,2,3],[6,4,2])` | `-1` |
| `linearFit(xs, ys)` | `linearFit([1,2,3],[3,5,7])` | `(2,1)` |
| `linearDetrend(xs)` | `linearDetrend([1,3,5])` | `[0,0,0]` |
| `residuals(actual, predicted)` | `residuals([2,5],[1,7])` | `[1,-2]` |
| `meanSquaredError(xs, ys)` | `meanSquaredError([1,3],[2,4])` | `1` |
| `rootMeanSquaredError(xs, ys)` | `rootMeanSquaredError([1,3],[2,4])` | `1` |
| `meanAbsoluteError(xs, ys)` | `meanAbsoluteError([1,3],[4,4])` | `2` |
| `rSquared(xs, ys)` | `rSquared([1,3],[2,2])` | `0` |
| `giniCoefficient(xs)` | `giniCoefficient([0,2])` | `0.5` |
| `lorenzCurve(xs)` | `lorenzCurve([0,2])` | `[(0,0),(0.5,0),(1,1)]` |
| `effectiveSampleSize(xs)` | `effectiveSampleSize([1,1,1])` | `3` |
| `herfindahlIndex(xs)` | `herfindahlIndex([1,1])` | `0.5` |

## Таблицы

| Операция | Вызов | Результат |
|---|---|---|
| `lookupOr(record, key, fallback)` | `lookupOr({a:null},'a',3)` | `null` |
| `requireKey(record, key)` | `requireKey({a:7},'a')` | `7` |
| `pick(record, fields)` | `pick({a:1,b:2},['b','c'])` | `{b:2}` |
| `omit(record, fields)` | `omit({a:1,b:2},['b'])` | `{a:1}` |
| `assoc(record, k, v)` | `assoc({a:2},'b',3)` | `{a:2,b:3}` |
| `renameKey(record, old, newKey)` | `renameKey({a:1,b:2},'a','x')` | `{b:2,x:1}` |
| `mergeRecords(xs)` | `mergeRecords([{a:1,b:2},{a:3}])` | `{a:3,b:2}` |
| `defaults(record, fallback)` | `defaults({a:null},{a:1,b:2})` | `{a:null,b:2}` |
| `mergeWith(xs, ys, f)` | `mergeWith({a:2,b:1},{a:3,c:4},(x,y)=>x+y)` | `{a:5,b:1,c:4}` |
| `mapValues(record, f)` | `mapValues({a:2,b:3},v=>v*v)` | `{a:4,b:9}` |
| `mapKeys(record, f)` | `mapKeys({a:2},k=>to_upper(k))` | `{A:2}` |
| `invertRecord(record)` | `invertRecord({x:'a',y:'b'})` | `{a:'x',b:'y'}` |
| `getPath(record, path)` | `getPath({a:{b:[3]}},['a','b',0])` | `Some(3)` |
| `setPath(record, path, value)` | `setPath({a:{b:1}},['a','b'],2)` | `{a:{b:2}}` |
| `deepMerge(xs, ys)` | `deepMerge({a:{x:1}},{a:{y:2}})` | `{a:{x:1,y:2}}` |
| `flattenPaths(record)` | `flattenPaths({a:{b:2},z:3})` | `[(['a','b'],2),(['z'],3)]` |
| `unflattenPaths(xs)` | `unflattenPaths([(['a','b'],2),(['x'],1)])` | `{a:{b:2},x:1}` |
| `recordDiff(xs, ys)` | `recordDiff({a:1,b:2},{a:3,c:4})` | `[('a',Some(1),Some(3)),('b',Some(2),None()),('c',None(),Some(4))]` |
| `column(rows, key)` | `column([{x:1},{x:2}],'x')` | `[1,2]` |
| `project(rows, fields)` | `project([{a:1,b:2}],['b'])` | `[{b:2}]` |
| `withColumn(rows, name, f)` | `withColumn([{x:2}],'y',r=>r.x*3)` | `[{x:2,y:6}]` |
| `tableSchema(rows)` | `tableSchema([{a:1},{b:2,a:3}])` | `['a','b']` |
| `toColumns(rows)` | `toColumns([{x:1,y:2},{x:3}])` | `{x:[1,3],y:[2,null]}` |
| `fromColumns(cols)` | `fromColumns({x:[1,2],y:[3,4]})` | `[{x:1,y:3},{x:2,y:4}]` |
| `fromRows(rows, headers)` | `fromRows([[1,2],[3,4]],['a','b'])` | `[{a:1,b:2},{a:3,b:4}]` |
| `toRows(rows, headers)` | `toRows([{a:1,b:2}],['b','a'])` | `[[2,1]]` |
| `indexBy(rows, f)` | `indexBy([{id:'a',v:2}],r=>r.id)` | `{a:{id:'a',v:2}}` |
| `uniqueIndex(rows, f)` | `uniqueIndex([{id:'a'}],r=>r.id)` | `Some({a:{id:'a'}})` |
| `groupPairs(xs, f)` | `groupPairs([2,3,4],x=>x%2)` | `[(0,[2,4]),(1,[3])]` |
| `summarize(xs, key, aggregate)` | `summarize([1,2,3],x=>x%2,sum)` | `[(1,4),(0,2)]` |
| `countBy(xs, key)` | `countBy(['aa','b','cc'],len)` | `[(2,2),(1,1)]` |
| `melt(rows, idFields, valueFields)` | `melt([{id:1,x:2,y:3}],['id'],['x','y'])` | `[{id:1,variable:'x',value:2},{id:1,variable:'y',value:3}]` |
| `pivot(rows, idFields, nameField, valueField)` | `pivot([{id:1,k:'x',v:3},{id:1,k:'y',v:4}],['id'],'k','v')` | `[{id:1,x:3,y:4}]` |
| `explode(rows, field)` | `explode([{id:1,x:[2,3]}],'x')` | `[{id:1,x:2},{id:1,x:3}]` |
| `semiJoin(xs, ys, lkey, rkey)` | `semiJoin([1,2,2,3],[2,4],x=>x,y=>y)` | `[2,2]` |
| `antiJoin(xs, ys, lkey, rkey)` | `antiJoin([1,2,1],[2],x=>x,y=>y)` | `[1,1]` |
| `groupJoin(xs, ys, lkey, rkey)` | `groupJoin([1,2],[2,2,3],x=>x,y=>y)` | `[(1,[]),(2,[2,2])]` |
| `leftJoin(xs, ys, lkey, rkey)` | `leftJoin([1,2],[2],x=>x,y=>y)` | `[(1,None()),(2,Some(2))]` |
| `fullJoin(xs, ys, lkey, rkey)` | `fullJoin([1,2],[2,3],x=>x,y=>y)` | `[(Some(1),None()),(Some(2),Some(2)),(None(),Some(3))]` |
| `asOfJoin(xs, ys, lkey, rkey)` | `asOfJoin([1,4,7],[2,5],x=>x,y=>y)` | `[(1,None()),(4,Some(2)),(7,Some(5))]` |
| `crossTab(rows, rkey, ckey)` | `crossTab([(1,'a'),(1,'a'),(2,'b')],p=>p[0],p=>p[1])` | `[((1,'a'),2),((2,'b'),1)]` |
| `groupTransform(rows, key, f)` | `groupTransform([1,2,3],x=>x%2,sum)` | `[4,2,4]` |

## Матрицы

| Операция | Вызов | Результат |
|---|---|---|
| `matrixShape(rows)` | `matrixShape([[1,2],[3,4]])` | `(2,2)` |
| `transpose(rows)` | `transpose([[1,2,3],[4,5,6]])` | `[[1,4],[2,5],[3,6]]` |
| `reshape(xs, rows, cols)` | `reshape([1,2,3,4],2,2)` | `[[1,2],[3,4]]` |
| `diagonal(rows)` | `diagonal([[1,2],[3,4]])` | `[1,4]` |
| `antiDiagonal(rows)` | `antiDiagonal([[1,2],[3,4]])` | `[2,3]` |
| `fromDiagonal(xs, fill)` | `fromDiagonal([2,3],0)` | `[[2,0],[0,3]]` |
| `matrixTrace(rows)` | `matrixTrace([[1,2],[3,4]])` | `5` |
| `rowSums(rows)` | `rowSums([[1,2],[3,4]])` | `[3,7]` |
| `columnSums(rows)` | `columnSums([[1,2],[3,4]])` | `[4,6]` |
| `matrixMap(rows, f)` | `matrixMap([[1,2],[3,4]],(r,c,x)=>r+c+x)` | `[[1,3],[4,6]]` |
| `matrixZip(xs, ys, f)` | `matrixZip([[1,2]],[[4,3]],(a,b)=>a+b)` | `[[5,5]]` |
| `matmul(xs, ys)` | `matmul([[1,2],[3,4]],[[1],[2]])` | `[[5],[11]]` |
| `matvec(rows, v)` | `matvec([[1,2],[3,4]],[2,1])` | `[4,10]` |
| `outerProduct(xs, ys)` | `outerProduct([2,3],[1,4])` | `[[2,8],[3,12]]` |
| `innerProduct(xs, ys)` | `innerProduct([1,2],[3,4])` | `11` |
| `kroneckerProduct(xs, ys)` | `kroneckerProduct([[1,2]],[[3],[4]])` | `[[3,6],[4,8]]` |
| `hadamardProduct(xs, ys)` | `hadamardProduct([[1,2]],[[3,4]])` | `[[3,8]]` |
| `gramMatrix(rows)` | `gramMatrix([[1,2],[2,1]])` | `[[5,4],[4,5]]` |
| `covarianceMatrix(rows)` | `covarianceMatrix([[1,2],[3,6]])` | `[[1,2],[2,4]]` |
| `correlationMatrix(rows)` | `correlationMatrix([[1,2],[3,6]])` | `[[1,1],[1,1]]` |
| `centerColumns(rows)` | `centerColumns([[1,2],[3,6]])` | `[[-1,-2],[1,2]]` |
| `standardizeColumns(rows)` | `standardizeColumns([[1,2],[3,6]])` | `[[-1,-1],[1,1]]` |
| `identityLike(rows)` | `identityLike([[9,8],[7,6]])` | `[[1,0],[0,1]]` |
| `lowerTriangle(rows, k)` | `lowerTriangle([[1,2],[3,4]],0)` | `[[1,0],[3,4]]` |
| `upperTriangle(rows, k)` | `upperTriangle([[1,2],[3,4]],0)` | `[[1,2],[0,4]]` |
| `matrixBand(rows, lo, hi)` | `matrixBand([[1,2],[3,4]],0,0)` | `[[1,0],[0,4]]` |
| `rotateMatrix(rows, turns)` | `rotateMatrix([[1,2,3],[4,5,6]],1)` | `[[4,1],[5,2],[6,3]]` |
| `submatrix(rows, rowIndices, colIndices)` | `submatrix([[1,2],[3,4]],[1,0],[1])` | `[[4],[2]]` |
| `deleteRowColumn(rows, i, j)` | `deleteRowColumn([[1,2],[3,4]],0,1)` | `[[3]]` |
| `augmentMatrix(xs, ys)` | `augmentMatrix([[1],[2]],[[3,4],[5,6]])` | `[[1,3,4],[2,5,6]]` |
| `blockDiagonal(blocks, fill)` | `blockDiagonal([[[1]],[[2,3]]],0)` | `[[1,0,0],[0,2,3]]` |
| `stackDepth(matrices)` | `stackDepth([[[1,2]],[[3,4]]])` | `[[[1,3],[2,4]]]` |
| `toTriplets(rows)` | `toTriplets([[0,2],[3,0]])` | `[(0,1,2),(1,0,3)]` |
| `fromTriplets(xs, h, w)` | `fromTriplets([(0,1,2),(1,0,3)],2,2)` | `[[0,2],[3,0]]` |
| `toCsr(rows)` | `toCsr([[0,2],[3,0]])` | `([0,1,2],[1,0],[2,3])` |
| `fromCsr(csr, width)` | `fromCsr(([0,1,2],[1,0],[2,3]),2)` | `[[0,2],[3,0]]` |
| `spiralOrder(rows)` | `spiralOrder([[1,2,3],[4,5,6]])` | `[1,2,3,6,5,4]` |
| `snakeOrder(rows)` | `snakeOrder([[1,2,3],[4,5,6]])` | `[1,2,3,6,5,4]` |
| `summedAreaTable(rows)` | `summedAreaTable([[1,2],[3,4]])` | `[[1,3],[4,10]]` |
| `boxSum(sat, top, left, bottom, right)` | `boxSum([[1,3],[4,10]],0,1,2,2)` | `6` |
| `matrixWindows(rows, h, w)` | `matrixWindows([[1,2,3],[4,5,6]],2,2)` | `[[[1,2],[4,5]],[[2,3],[5,6]]]` |
| `convolve2d(rows, kernel)` | `convolve2d([[1,2],[3,4]],[[1,1]])` | `[[3],[7]]` |
| `isSymmetric(rows)` | `isSymmetric([[1,2],[2,3]])` | `true` |
| `frobeniusNorm(rows)` | `frobeniusNorm([[3,0],[0,4]])` | `5` |
| `matrixPower(rows, n)` | `matrixPower([[1,1],[0,1]],3)` | `[[1,3],[0,1]]` |
| `rowEchelon(rows)` | `rowEchelon([[2,4],[1,3]])` | `[[1,2],[0,1]]` |
| `reducedRowEchelon(rows)` | `reducedRowEchelon([[2,4],[1,3]])` | `[[1,0],[0,1]]` |
| `matrixRank(rows)` | `matrixRank([[1,2],[2,4]])` | `1` |
| `matrixInverse(rows)` | `matrixInverse([[2,0],[0,4]])` | `Some([[0.5,0],[0,0.25]])` |
| `determinant(rows)` | `determinant([[1,2],[3,4]])` | `-2` |
| `cofactorMatrix(rows)` | `cofactorMatrix([[1,2],[3,4]])` | `[[4,-3],[-2,1]]` |
| `solveLinear(rows, b)` | `solveLinear([[2,0],[0,4]],[6,8])` | `Some([3,2])` |
| `toeplitz(col, row)` | `toeplitz([1,2,3],[1,4])` | `[[1,4],[2,1],[3,2]]` |
| `circulant(xs)` | `circulant([1,2,3])` | `[[1,2,3],[3,1,2],[2,3,1]]` |
| `vandermonde(xs, n)` | `vandermonde([2,3],3)` | `[[1,2,4],[1,3,9]]` |

## Графы

| Операция | Вызов | Результат |
|---|---|---|
| `vertices(edges)` | `vertices([(1,2),(1,3),(2,1)])` | `[1,2,3]` |
| `successors(edges, v)` | `successors([(1,2),(1,3),(1,2)],1)` | `[2,3]` |
| `predecessors(edges, v)` | `predecessors([(1,3),(2,3)],3)` | `[1,2]` |
| `reverseEdges(edges)` | `reverseEdges([(1,2),(3,1)])` | `[(2,1),(1,3)]` |
| `undirectedEdges(edges)` | `undirectedEdges([(1,2),(1,1)])` | `[(1,2),(1,1),(2,1)]` |
| `adjacencyList(edges)` | `adjacencyList([(1,2),(1,3)])` | `[(1,[2,3]),(2,[]),(3,[])]` |
| `fromAdjacency(rows)` | `fromAdjacency([(1,[2,3]),(2,[])])` | `[(1,2),(1,3)]` |
| `adjacencyMatrix(edges, labels)` | `adjacencyMatrix([(1,2),(1,2)],[1,2])` | `[[0,2],[0,0]]` |
| `fromAdjacencyMatrix(rows, labels)` | `fromAdjacencyMatrix([[0,2],[0,0]],['a','b'])` | `[('a','b'),('a','b')]` |
| `incidenceMatrix(edges, labels)` | `incidenceMatrix([(1,2),(2,3)],[1,2,3])` | `[[-1,0],[1,-1],[0,1]]` |
| `degreeTable(edges)` | `degreeTable([(1,2),(1,2),(2,3)])` | `[(1,0,2),(2,2,1),(3,1,0)]` |
| `graphSources(edges)` | `graphSources([(1,3),(2,3)])` | `[1,2]` |
| `graphSinks(edges)` | `graphSinks([(1,3),(2,3)])` | `[3]` |
| `inducedSubgraph(edges, labels)` | `inducedSubgraph([(1,2),(2,3),(3,1)],[1,3])` | `[(3,1)]` |
| `breadthFirst(edges, start)` | `breadthFirst([(1,2),(1,3),(2,4)],1)` | `[1,2,3,4]` |
| `depthFirst(edges, start)` | `depthFirst([(1,2),(1,3),(2,4)],1)` | `[1,2,4,3]` |
| `bfsLayers(edges, start)` | `bfsLayers([(1,2),(1,3),(2,4)],1)` | `[[1],[2,3],[4]]` |
| `shortestPath(edges, start, end)` | `shortestPath([(1,2),(2,4),(1,4)],1,4)` | `Some([1,4])` |
| `allSimplePaths(edges, start, end)` | `allSimplePaths([(1,2),(2,3),(1,3)],1,3)` | `[[1,2,3],[1,3]]` |
| `connectedComponents(edges)` | `connectedComponents([(1,2),(3,4),(5,5)])` | `[[1,2],[3,4],[5]]` |
| `strongComponents(edges)` | `strongComponents([(1,2),(2,1),(2,3)])` | `[[1,2],[3]]` |
| `topologicalOrder(edges)` | `topologicalOrder([(1,3),(2,3)])` | `Some([1,2,3])` |
| `transitiveClosure(edges)` | `transitiveClosure([(1,2),(2,3)])` | `[(1,2),(1,3),(2,3)]` |
| `transitiveReduction(edges)` | `transitiveReduction([(1,2),(2,3),(1,3)])` | `[(1,2),(2,3)]` |
| `condensationGraph(edges)` | `condensationGraph([(1,2),(2,1),(2,3)])` | `([[1,2],[3]],[(0,1)])` |
| `graphDistances(edges, start)` | `graphDistances([(1,2),(2,3)],1)` | `[(1,0),(2,1),(3,2)]` |
| `graphDiameter(edges)` | `graphDiameter([(1,2),(2,3)])` | `Some(2)` |
| `graphCenter(edges)` | `graphCenter([(1,2),(2,3)])` | `[2]` |
| `bridges(edges)` | `bridges([(1,2),(2,3),(3,1),(3,4)])` | `[(3,4)]` |
| `triangles(edges)` | `triangles([(1,2),(2,3),(1,3)])` | `[[1,2,3]]` |
| `bipartition(edges)` | `bipartition([(1,2),(2,3)])` | `Some(([1,3],[2]))` |
| `greedyColoring(edges)` | `greedyColoring([(1,2),(2,3),(1,3)])` | `[(1,0),(2,1),(3,2)]` |
| `minimumSpanningForest(edges)` | `minimumSpanningForest([(1,2,5),(2,3,1),(1,3,2)])` | `[(2,3,1),(1,3,2)]` |
| `lineGraph(edges)` | `lineGraph([(1,2),(2,3),(4,5)])` | `[(0,1)]` |
| `graphComplement(edges, labels)` | `graphComplement([(1,2)],[1,2,3])` | `[(1,3),(2,1),(2,3),(3,1),(3,2)]` |

## Интервалы

| Операция | Вызов | Результат |
|---|---|---|
| `mergeIntervals(xs)` | `mergeIntervals([(1,4),(2,6),(9,10)])` | `[(1,6),(9,10)]` |
| `intervalIntersection(xs, ys)` | `intervalIntersection([(1,4),(6,9)],[(2,7)])` | `[(2,4),(6,7)]` |
| `intervalDifference(xs, ys)` | `intervalDifference([(1,8)],[(2,3),(5,7)])` | `[(1,2),(3,5),(7,8)]` |
| `intervalGaps(xs)` | `intervalGaps([(1,3),(6,8),(9,10)])` | `[(3,6),(8,9)]` |
| `coveredLength(xs)` | `coveredLength([(1,4),(2,6)])` | `5` |
| `intervalHull(xs)` | `intervalHull([(3,5),(1,2)])` | `Some((1,5))` |
| `intervalEvents(xs)` | `intervalEvents([(0,2),(1,3)])` | `[(0,1),(1,1),(2,-1),(3,-1)]` |
| `coverageSegments(xs)` | `coverageSegments([(0,2),(1,3)])` | `[(0,1,1),(1,2,2),(2,3,1)]` |
| `peakConcurrency(xs)` | `peakConcurrency([(0,3),(1,2),(1,4)])` | `3` |
| `intervalDepthAt(xs, x)` | `intervalDepthAt([(0,2),(1,3)],2)` | `1` |
| `clipIntervals(xs, lo, hi)` | `clipIntervals([(-2,3),(1,9)],0,5)` | `[(0,3),(1,5)]` |
| `intervalJoin(xs, ys)` | `intervalJoin([(0,3),(4,6)],[(2,4),(5,7)])` | `[((0,3),(2,4)),((4,6),(5,7))]` |
| `intervalSchedule(xs)` | `intervalSchedule([(0,4),(1,2),(2,3),(3,6)])` | `[(1,2),(2,3),(3,6)]` |
| `assignLanes(xs)` | `assignLanes([(0,3),(1,2),(2,4)])` | `[0,1,1]` |
| `weightedIntervalSchedule(xs)` | `weightedIntervalSchedule([(0,3,4),(0,1,3),(1,3,3)])` | `[(0,1,3),(1,3,3)]` |
| `integerRuns(xs)` | `integerRuns([5,2,1,4,4])` | `[(1,3),(4,6)]` |
| `expandIntervals(xs)` | `expandIntervals([(1,3),(4,6)])` | `[1,2,4,5]` |
| `maskToIntervals(mask)` | `maskToIntervals([false,true,true,false,true])` | `[(1,3),(4,5)]` |
| `intervalsToMask(xs, n)` | `intervalsToMask([(1,3),(4,5)],5)` | `[false,true,true,false,true]` |
| `intervalOffsets(lengths)` | `intervalOffsets([2,0,3])` | `[(0,2),(2,2),(2,5)]` |
| `splitByLengths(xs, lengths)` | `splitByLengths([1,2,3],[2,0,1])` | `[[1,2],[],[3]]` |
| `partitionByWeight(xs, capacity, weight)` | `partitionByWeight([2,3,4,1],5,x=>x)` | `[[2,3],[4,1]]` |
| `firstFitBins(xs, capacity)` | `firstFitBins([4,3,2,1],5)` | `[[4,1],[3,2]]` |

## Метрики

| Операция | Вызов | Результат |
|---|---|---|
| `euclideanDistance(xs, ys)` | `euclideanDistance([1,2],[4,6])` | `5` |
| `manhattanDistance(xs, ys)` | `manhattanDistance([1,2],[4,6])` | `7` |
| `chebyshevDistance(xs, ys)` | `chebyshevDistance([1,2],[4,6])` | `4` |
| `minkowskiDistance(xs, ys, p)` | `minkowskiDistance([0,0],[3,4],2)` | `5` |
| `canberraDistance(xs, ys)` | `canberraDistance([0,1],[0,3])` | `0.5` |
| `brayCurtis(xs, ys)` | `brayCurtis([1,2],[2,1])` | `0.3333333333333333` |
| `cosineSimilarity(xs, ys)` | `cosineSimilarity([1,0],[0,1])` | `0` |
| `hammingDistance(xs, ys)` | `hammingDistance(['a','b'],['b','b'])` | `1` |
| `editDistance(xs, ys)` | `editDistance(['a','b','c'],['b','d'])` | `2` |
| `longestCommonSubsequence(xs, ys)` | `longestCommonSubsequence([1,2,3,4],[2,4])` | `[2,4]` |
| `longestCommonSlice(xs, ys)` | `longestCommonSlice([0,1,2,3],[1,2,8])` | `[1,2]` |
| `dynamicTimeWarping(xs, ys)` | `dynamicTimeWarping([1,2,2],[1,2])` | `0` |
| `nearestNeighbors(points, query, n)` | `nearestNeighbors([[0],[4],[2]],[3],2)` | `[[4],[2]]` |
| `distanceMatrix(points, metric)` | `distanceMatrix([[0],[2]],euclideanDistance)` | `[[0,2],[2,0]]` |
| `hausdorffDistance(xs, ys)` | `hausdorffDistance([[0],[2]],[[1]])` | `1` |
| `earthMover1d(xs, ys)` | `earthMover1d([1,0,0],[0,0,1])` | `2` |
| `hellingerDistance(xs, ys)` | `hellingerDistance([1,0],[0,1])` | `1` |
| `bhattacharyyaCoefficient(xs, ys)` | `bhattacharyyaCoefficient([1,0],[0,1])` | `0` |
| `variationDistance(xs, ys)` | `variationDistance([1,0],[0,1])` | `1` |
| `confusionMatrix(actual, predicted, labels)` | `confusionMatrix(['a','b','a'],['b','b','a'],['a','b'])` | `[[1,1],[0,1]]` |
| `accuracy(actual, predicted)` | `accuracy([1,1,0,0],[1,0,0,0])` | `0.75` |
| `binaryCounts(actual, predicted, pos)` | `binaryCounts([1,1,0,0],[1,0,1,0],1)` | `(1,1,1,1)` |
| `precisionScore(actual, predicted, pos)` | `precisionScore([1,0,1],[1,1,0],1)` | `0.5` |
| `recallScore(actual, predicted, pos)` | `recallScore([1,1,0],[1,0,0],1)` | `0.5` |
| `specificityScore(actual, predicted, pos)` | `specificityScore([1,0,0],[1,1,0],1)` | `0.5` |
| `fBetaScore(actual, predicted, pos, beta)` | `fBetaScore([1,1,0],[1,0,1],1,1)` | `0.5` |
| `matthewsCorrelation(actual, predicted, pos)` | `matthewsCorrelation([1,0,1,0],[1,0,1,0],1)` | `1` |
| `balancedAccuracy(actual, predicted, pos)` | `balancedAccuracy([1,1,0,0],[1,0,0,0],1)` | `0.75` |
| `rocAuc(actual, scores, pos)` | `rocAuc([1,0,1],[3,1,2],1)` | `1` |
| `averagePrecision(actual, scores, pos)` | `averagePrecision([1,0,1],[3,1,2],1)` | `1` |
| `brierScore(actual, probabilities, pos)` | `brierScore([1,0],[0.5,0.5],1)` | `0.25` |

## Полиномы

| Операция | Вызов | Результат |
|---|---|---|
| `trimPolynomial(xs)` | `trimPolynomial([1,2,0,0])` | `[1,2]` |
| `polyEvaluate(xs, x)` | `polyEvaluate([1,2,3],2)` | `17` |
| `polyDerivative(xs)` | `polyDerivative([2,3,4])` | `[3,8]` |
| `polyIntegral(xs, constant)` | `polyIntegral([2,4],3)` | `[3,2,2]` |
| `polyAdd(xs, ys)` | `polyAdd([1,2],[3,4,5])` | `[4,6,5]` |
| `polyCompose(xs, ys)` | `polyCompose([1,2,1],[0,2])` | `[1,4,4]` |
| `polyPower(xs, n)` | `polyPower([1,1],3)` | `[1,3,3,1]` |
| `polyDivMod(xs, ys)` | `polyDivMod([-1,0,1],[-1,1])` | `([1,1],[])` |
| `polyGcd(xs, ys)` | `polyGcd([-1,0,1],[-1,1])` | `[-1,1]` |
| `polyFromRoots(roots)` | `polyFromRoots([1,2])` | `[2,-3,1]` |
| `syntheticDivision(xs, x)` | `syntheticDivision([2,-3,1],1)` | `([-2,1],0)` |
| `taylorShift(xs, x)` | `taylorShift([0,0,1],2)` | `[4,4,1]` |
| `lagrangeInterpolate(points, x)` | `lagrangeInterpolate([(0,1),(1,3),(2,7)],3)` | `13` |
| `dividedDifferences(points)` | `dividedDifferences([(0,1),(1,3),(2,7)])` | `[1,2,1]` |
| `piecewiseLinear(points, x)` | `piecewiseLinear([(0,1),(2,5),(4,7)],1)` | `3` |
| `finiteDifferenceTable(xs)` | `finiteDifferenceTable([1,4,9])` | `[[1,4,9],[3,5],[2]]` |
| `extrapolateNext(xs)` | `extrapolateNext([1,4,9])` | `16` |
| `rationalEvaluate(numerator, denominator, x)` | `rationalEvaluate([1,1],[1,-1],2)` | `-3` |
| `bernsteinEvaluate(coeffs, t)` | `bernsteinEvaluate([1,3,9],0.5)` | `4` |
| `seriesReciprocal(xs, n)` | `seriesReciprocal([1,-1],4)` | `[1,1,1,1]` |
| `linearRecurrence(seed, coeffs, n)` | `linearRecurrence([0,1],[1,1],7)` | `[0,1,1,2,3,5,8]` |
| `cyclicConvolution(xs, ys)` | `cyclicConvolution([1,2,3],[1,1,0])` | `[4,3,5]` |
| `complexProduct(xs, ys)` | `complexProduct([1,2],[3,4])` | `[-5,10]` |
| `complexQuotient(xs, ys)` | `complexQuotient([2,4],[0,2])` | `[2,-1]` |
| `complexConjugates(xs)` | `complexConjugates([[1,2],[0,-1]])` | `[[1,-2],[0,1]]` |
| `dft(xs)` | `dft([1,0])` | `[[1,0],[1,0]]` |
| `inverseDft(xs)` | `inverseDft([[2,0]])` | `[[2,0]]` |
| `powerSpectrum(xs)` | `powerSpectrum([1,0])` | `[0.5,0.5]` |

## Кодирование

| Операция | Вызов | Результат |
|---|---|---|
| `deltaEncode(xs)` | `deltaEncode([5,8,7])` | `[5,3,-1]` |
| `deltaOfDelta(xs)` | `deltaOfDelta([2,5,9,14])` | `[2,3,1,1]` |
| `undoDeltaOfDelta(xs)` | `undoDeltaOfDelta([2,3,1,1])` | `[2,5,9,14]` |
| `packBits(bits)` | `packBits([true,false,true])` | `[160]` |
| `unpackBits(bytes, n)` | `unpackBits([160],3)` | `[true,false,true]` |
| `toBaseDigits(xs, base)` | `toBaseDigits([0,10,31],16)` | `[[0],[10],[1,15]]` |
| `fromBaseDigits(rows, base)` | `fromBaseDigits([[0],[10],[1,15]],16)` | `[0,10,31]` |
| `encodeVarints(xs)` | `encodeVarints([1,128,300])` | `[1,128,1,172,2]` |
| `decodeVarints(bytes)` | `decodeVarints([1,128,1,172,2])` | `[1,128,300]` |
| `zigzagEncode(xs)` | `zigzagEncode([0,-1,1,-2])` | `[0,1,2,3]` |
| `zigzagDecode(xs)` | `zigzagDecode([0,1,2,3])` | `[0,-1,1,-2]` |
| `grayEncode(xs)` | `grayEncode([0,1,2,3])` | `[0,1,3,2]` |
| `grayDecode(xs)` | `grayDecode([0,1,3,2])` | `[0,1,2,3]` |
| `packNibbles(xs)` | `packNibbles([10,11,1,2])` | `[171,18]` |
| `unpackNibbles(xs)` | `unpackNibbles([171,18])` | `[10,11,1,2]` |
| `packWordsLE(xs, width)` | `packWordsLE([258,513],2)` | `[2,1,1,2]` |
| `unpackWordsLE(xs, width)` | `unpackWordsLE([2,1,1,2],2)` | `[258,513]` |
| `fletcher16(xs)` | `fletcher16([1,2,3])` | `2566` |
| `adler32(xs)` | `adler32([1,2,3])` | `851975` |
| `crc32(xs)` | `crc32([49,50,51,52,53,54,55,56,57])` | `3421780262` |
| `moveToFront(xs, alphabet)` | `moveToFront(['b','a','b'],['a','b'])` | `[1,1,1]` |
| `undoMoveToFront(indices, alphabet)` | `undoMoveToFront([1,1,1],['a','b'])` | `['b','a','b']` |
| `burrowsWheeler(xs)` | `burrowsWheeler(['b','a','a'])` | `(['b','a','a'],2)` |
| `inverseBurrowsWheeler(lastColumn, index)` | `inverseBurrowsWheeler(['b','a','a'],2)` | `['b','a','a']` |
| `frontCode(rows)` | `frontCode([[1,2,3],[1,2,8],[9]])` | `[(0,[1,2,3]),(2,[8]),(0,[9])]` |
| `undoFrontCode(xs)` | `undoFrontCode([(0,[1,2]),(1,[9])])` | `[[1,2],[1,9]]` |
| `dictionaryEncodeRows(rows)` | `dictionaryEncodeRows([['x','y'],['x']])` | `(['x','y'],[[0,1],[0]])` |
| `dictionaryDecodeRows(dict, rows)` | `dictionaryDecodeRows(['x','y'],[[0,1],[0]])` | `[['x','y'],['x']]` |

## Геометрия ломаных

| Операция | Вызов | Результат |
|---|---|---|
| `boundingBox(points)` | `boundingBox([[2,5],[-1,6],[3,0]])` | `Some(([-1,0],[3,6]))` |
| `centroid(points)` | `centroid([[0,2],[4,6]])` | `[2,4]` |
| `weightedCentroid(points, weights)` | `weightedCentroid([[0,2],[4,6]],[1,3])` | `[3,5]` |
| `polylineLength(points)` | `polylineLength([[0,0],[3,4],[3,6]])` | `7` |
| `arcLengths(points)` | `arcLengths([[0,0],[3,4],[3,6]])` | `[0,5,7]` |
| `interpolatePath(points, distance)` | `interpolatePath([[0,0],[4,0],[4,4]],6)` | `[4,2]` |
| `resamplePath(points, n)` | `resamplePath([[0,0],[4,0],[4,4]],3)` | `[[0,0],[4,0],[4,4]]` |
| `closeRing(points)` | `closeRing([[0,0],[1,0],[1,1]])` | `[[0,0],[1,0],[1,1],[0,0]]` |
| `signedArea(points)` | `signedArea([[0,0],[2,0],[0,2]])` | `2` |
| `polygonCentroid(points)` | `polygonCentroid([[0,0],[3,0],[0,3]])` | `[1,1]` |
| `pointInPolygon(points, q)` | `pointInPolygon([[0,0],[4,0],[4,4],[0,4]],[2,2])` | `true` |
| `convexHull(points)` | `convexHull([[1,1],[0,0],[2,0],[0,2]])` | `[[0,0],[2,0],[0,2]]` |
| `closestPair(points)` | `closestPair([[0,0],[5,0],[6,0]])` | `Some(([5,0],[6,0]))` |
| `projectToSegment(segment, q)` | `projectToSegment([[0,0],[4,0]],[2,3])` | `[2,0]` |
| `nearestPointOnPath(points, q)` | `nearestPointOnPath([[0,0],[4,0],[4,4]],[3,2])` | `Some([4,2])` |
| `simplifyPath(points, tolerance)` | `simplifyPath([[0,0],[1,0],[2,0]],0)` | `[[0,0],[2,0]]` |
| `bezierPoint(points, t)` | `bezierPoint([[0,0],[2,4],[4,0]],0.5)` | `[2,2]` |
| `splitBezier(points, t)` | `splitBezier([[0,0],[4,0]],0.5)` | `([[0,0],[2,0]],[[2,0],[4,0]])` |
| `chaikin(points)` | `chaikin([[0,0],[4,0]])` | `[[0,0],[1,0],[3,0],[4,0]]` |
| `translatePoints(points, delta)` | `translatePoints([[0,1],[2,3]],[4,-1])` | `[[4,0],[6,2]]` |
| `transformPoints(points, matrix, offset)` | `transformPoints([[1,2]],[[0,-1],[1,0]],[3,0])` | `[[1,1]]` |
| `centerPoints(points)` | `centerPoints([[0,0],[4,2]])` | `[[-2,-1],[2,1]]` |
| `turningCosines(points)` | `turningCosines([[0,0],[1,0],[1,1]])` | `[0]` |
| `taxicabPath(points)` | `taxicabPath([[0,0],[3,4],[2,5]])` | `9` |
| `voxelGroups(points, size)` | `voxelGroups([[0,1],[1,0],[3,0]],2)` | `[([0,0],[[0,1],[1,0]]),([1,0],[[3,0]])]` |
