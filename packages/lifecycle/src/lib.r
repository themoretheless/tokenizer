//! Lifecycle & explicit DI primitives for Rush 0.1.0 (`OnceCell`, `Lazy`, `DynLazy`, `SyncOnce`, `Scope`).

// ---------------------------------------------------------------------------
// 1. Generic OnceCell<T>
// ---------------------------------------------------------------------------

/// Single-assignment lazy container for arbitrary Rush values (`T`).
struct OnceCell<T> {
    value: T,
    initialized: int
}

/// Creates an uninitialized `OnceCell<T>` with a typed placeholder value.
pub fn once_cell_new<T>(placeholder: T) -> OnceCell<T> {
    return OnceCell { value: placeholder, initialized: 0 }
}

impl<T> OnceCell<T> {
    /// Returns `1` if a value has been stored, `0` otherwise.
    fn is_init(self) -> int {
        return self.initialized
    }

    /// Stores `v` if uninitialized and returns `1`; otherwise keeps the existing value and returns `0`.
    fn set(mut self, v: T) -> int {
        if self.initialized != 0 { return 0 }
        self.value = v
        self.initialized = 1
        return 1
    }

    /// Returns the stored value if initialized, or `fallback` otherwise.
    fn get_or(self, fallback: T) -> T {
        if self.initialized != 0 { return self.value }
        return fallback
    }

    /// Clears the cell with `placeholder` and returns the previous `initialized` state (`0` or `1`).
    fn reset(mut self, placeholder: T) -> int {
        let prev = self.initialized
        self.value = placeholder
        self.initialized = 0
        return prev
    }
}

// ---------------------------------------------------------------------------
// 2. Static Monomorphized Lazy (zero dynamic dispatch)
// ---------------------------------------------------------------------------

/// Deferred factory returning an `int` dependency or handle.
trait LazyInitInt {
    fn init(mut self) -> int
}

/// Deferred factory returning a `float` dependency or metric.
trait LazyInitFloat {
    fn init(mut self) -> float
}

/// Deferred factory returning a `str` dependency or identifier.
trait LazyInitStr {
    fn init(mut self) -> str
}

/// Monomorphized lazy `int` provider backed by concrete factory `F`.
/// Construct directly: `LazyInt<MyFactory> { factory: f, value: 0, initialized: 0 }`.
struct LazyInt<F: LazyInitInt> {
    factory: F,
    value: int,
    initialized: int
}

impl<F: LazyInitInt> LazyInt<F> {
    fn is_init(self) -> int {
        return self.initialized
    }

    fn get(mut self) -> int {
        if self.initialized == 0 {
            self.value = self.factory.init()
            self.initialized = 1
        }
        return self.value
    }

    fn peek_or(self, fallback: int) -> int {
        if self.initialized != 0 { return self.value }
        return fallback
    }

    fn reset(mut self) -> int {
        let prev = self.initialized
        self.value = 0
        self.initialized = 0
        return prev
    }
}

/// Monomorphized lazy `float` provider backed by concrete factory `F`.
/// Construct directly: `LazyFloat<MyFactory> { factory: f, value: 0.0, initialized: 0 }`.
struct LazyFloat<F: LazyInitFloat> {
    factory: F,
    value: float,
    initialized: int
}

impl<F: LazyInitFloat> LazyFloat<F> {
    fn is_init(self) -> int {
        return self.initialized
    }

    fn get(mut self) -> float {
        if self.initialized == 0 {
            self.value = self.factory.init()
            self.initialized = 1
        }
        return self.value
    }

    fn peek_or(self, fallback: float) -> float {
        if self.initialized != 0 { return self.value }
        return fallback
    }

    fn reset(mut self) -> int {
        let prev = self.initialized
        self.value = 0.0
        self.initialized = 0
        return prev
    }
}

/// Monomorphized lazy `str` provider backed by concrete factory `F`.
/// Construct directly: `LazyStr<MyFactory> { factory: f, value: "", initialized: 0 }`.
struct LazyStr<F: LazyInitStr> {
    factory: F,
    value: str,
    initialized: int
}

impl<F: LazyInitStr> LazyStr<F> {
    fn is_init(self) -> int {
        return self.initialized
    }

    fn get(mut self) -> str {
        if self.initialized == 0 {
            self.value = self.factory.init()
            self.initialized = 1
        }
        return self.value
    }

    fn peek_or(self, fallback: str) -> str {
        if self.initialized != 0 { return self.value }
        return fallback
    }

    fn reset(mut self) -> int {
        let prev = self.initialized
        self.value = ""
        self.initialized = 0
        return prev
    }
}

// ---------------------------------------------------------------------------
// 3. Dynamic DynLazy (runtime-swappable DI via dyn Trait)
// ---------------------------------------------------------------------------

/// Dynamic lazy `int` provider whose factory can be swapped at runtime (`dyn LazyInitInt`).
struct DynLazyInt {
    factory: dyn LazyInitInt,
    value: int,
    initialized: int
}

/// Wraps any `LazyInitInt` implementation into a `DynLazyInt`.
pub fn dyn_lazy_int<F: LazyInitInt>(factory: F) -> DynLazyInt {
    return DynLazyInt { factory: factory, value: 0, initialized: 0 }
}

impl DynLazyInt {
    fn is_init(self) -> int {
        return self.initialized
    }

    fn get(mut self) -> int {
        if self.initialized == 0 {
            self.value = self.factory.init()
            self.initialized = 1
        }
        return self.value
    }

    fn peek_or(self, fallback: int) -> int {
        if self.initialized != 0 { return self.value }
        return fallback
    }

    fn reset(mut self) -> int {
        let prev = self.initialized
        self.value = 0
        self.initialized = 0
        return prev
    }
}

/// Dynamic lazy `float` provider whose factory can be swapped at runtime (`dyn LazyInitFloat`).
struct DynLazyFloat {
    factory: dyn LazyInitFloat,
    value: float,
    initialized: int
}

/// Wraps any `LazyInitFloat` implementation into a `DynLazyFloat`.
pub fn dyn_lazy_float<F: LazyInitFloat>(factory: F) -> DynLazyFloat {
    return DynLazyFloat { factory: factory, value: 0.0, initialized: 0 }
}

impl DynLazyFloat {
    fn is_init(self) -> int {
        return self.initialized
    }

    fn get(mut self) -> float {
        if self.initialized == 0 {
            self.value = self.factory.init()
            self.initialized = 1
        }
        return self.value
    }

    fn peek_or(self, fallback: float) -> float {
        if self.initialized != 0 { return self.value }
        return fallback
    }

    fn reset(mut self) -> int {
        let prev = self.initialized
        self.value = 0.0
        self.initialized = 0
        return prev
    }
}

/// Dynamic lazy `str` provider whose factory can be swapped at runtime (`dyn LazyInitStr`).
struct DynLazyStr {
    factory: dyn LazyInitStr,
    value: str,
    initialized: int
}

/// Wraps any `LazyInitStr` implementation into a `DynLazyStr`.
pub fn dyn_lazy_str<F: LazyInitStr>(factory: F) -> DynLazyStr {
    return DynLazyStr { factory: factory, value: "", initialized: 0 }
}

impl DynLazyStr {
    fn is_init(self) -> int {
        return self.initialized
    }

    fn get(mut self) -> str {
        if self.initialized == 0 {
            self.value = self.factory.init()
            self.initialized = 1
        }
        return self.value
    }

    fn peek_or(self, fallback: str) -> str {
        if self.initialized != 0 { return self.value }
        return fallback
    }

    fn reset(mut self) -> int {
        let prev = self.initialized
        self.value = ""
        self.initialized = 0
        return prev
    }
}

// ---------------------------------------------------------------------------
// 4. Thread-Safe SyncOnceInt & SyncOnceFloat (multi-core via Mutex)
// ---------------------------------------------------------------------------

/// Multi-core thread-safe once-cell for `int` (`state[0]=initialized`, `state[1]=value`, `state[2]=init_count`).
struct SyncOnceInt {
    state: Mutex<i64_buf>
}

/// Creates a new uninitialized `SyncOnceInt`.
pub fn sync_once_int_new() -> SyncOnceInt {
    mut buf = i64_buf(4)
    buf[0] = 0
    buf[1] = 0
    buf[2] = 0
    return SyncOnceInt { state: mutex(buf) }
}

impl SyncOnceInt {
    fn is_init(self) -> int {
        return self.state.lock(b => b[0])
    }

    fn init_count(self) -> int {
        return self.state.lock(b => b[2])
    }

    fn get_or_set(self, val: int) -> int {
        return self.state.lock(b => {
            if b[0] == 0 {
                b[1] = val
                b[2] += 1
                b[0] = 1
            }
            b[1]
        })
    }

    fn get_or(self, fallback: int) -> int {
        return self.state.lock(b => {
            mut out = fallback
            if b[0] != 0 { out = b[1] }
            out
        })
    }

    fn reset(self) -> int {
        return self.state.lock(b => {
            let prev = b[0]
            b[0] = 0
            b[1] = 0
            prev
        })
    }
}

/// Initializes `cell` via `factory` if not yet initialized and returns the cached `int`.
pub fn sync_once_int_init<F: LazyInitInt>(cell: SyncOnceInt, mut factory: F) -> int {
    if cell.is_init() != 0 {
        return cell.get_or(0)
    }
    let candidate = factory.init()
    return cell.get_or_set(candidate)
}

/// Multi-core thread-safe once-cell for `float` (`state[0]=initialized`, `state[1]=value`, `state[2]=init_count`).
struct SyncOnceFloat {
    state: Mutex<f64_buf>
}

/// Creates a new uninitialized `SyncOnceFloat`.
pub fn sync_once_float_new() -> SyncOnceFloat {
    mut buf = f64_buf(4)
    buf[0] = 0.0
    buf[1] = 0.0
    buf[2] = 0.0
    return SyncOnceFloat { state: mutex(buf) }
}

impl SyncOnceFloat {
    fn is_init(self) -> int {
        return int(self.state.lock(f => f[0]))
    }

    fn init_count(self) -> int {
        return int(self.state.lock(f => f[2]))
    }

    fn get_or_set(self, v: float) -> float {
        return self.state.lock(f => {
            if f[0] == 0.0 {
                f[1] = v
                f[2] += 1.0
                f[0] = 1.0
            }
            f[1]
        })
    }

    fn get_or(self, fallback: float) -> float {
        return self.state.lock(f => {
            mut out = fallback
            if f[0] != 0.0 { out = f[1] }
            out
        })
    }

    fn reset(self) -> int {
        return int(self.state.lock(f => {
            let prev = f[0]
            f[0] = 0.0
            f[1] = 0.0
            prev
        }))
    }
}

// ---------------------------------------------------------------------------
// 5. Request / Transaction Scope with LIFO Disposable Cleanup
// ---------------------------------------------------------------------------

/// Scoped resource cleaned up in strict LIFO order when its owning `Scope` closes.
trait Disposable {
    fn dispose(mut self) -> int
}

struct NoopDisposable {
    dummy: int
}

impl Disposable for NoopDisposable {
    fn dispose(mut self) -> int {
        return 0
    }
}

/// Fixed-capacity request/transaction scope (`meta[0]=count`, `meta[1]=closed`, `meta[2]=last_errors`).
struct Scope {
    items: dyn Disposable[],
    meta: i64_buf,
    cap: int
}

/// Creates a new `Scope` with capacity clamped to at least `1`.
pub fn scope_new(cap: int) -> Scope {
    let effective_cap = if cap < 1 { 1 } else { cap }
    mut meta = i64_buf(4)
    meta[0] = 0
    meta[1] = 0
    meta[2] = 0
    return Scope {
        items: array(effective_cap, dyn Disposable(NoopDisposable { dummy: 0 })),
        meta: meta,
        cap: effective_cap
    }
}

/// Registers `item` in `sc`; returns new count (`>= 1`), `-1` if closed, or `-2` if at capacity.
pub fn scope_register<T: Disposable>(mut sc: Scope, item: T) -> int {
    if sc.meta[1] != 0 { return -1 }
    let idx = sc.meta[0]
    if idx >= sc.cap { return -2 }
    sc.items[idx] = item
    sc.meta[0] = idx + 1
    return idx + 1
}

/// Closes `sc` idempotently, disposing all registered resources in reverse (LIFO) order and returning error count.
pub fn scope_close(mut sc: Scope) -> int {
    if sc.meta[1] != 0 { return 0 }
    sc.meta[1] = 1
    mut i = sc.meta[0] - 1
    mut errs = 0
    while i >= 0 {
        mut d: dyn Disposable = sc.items[i]
        if d.dispose() != 0 { errs += 1 }
        i -= 1
    }
    sc.meta[2] = errs
    return errs
}

/// Returns `1` if `sc` has been closed, `0` otherwise.
pub fn scope_is_closed(sc: Scope) -> int {
    return sc.meta[1]
}

/// Returns the number of resources registered in `sc`.
pub fn scope_count(sc: Scope) -> int {
    return sc.meta[0]
}

/// Returns the maximum resource capacity of `sc`.
pub fn scope_cap(sc: Scope) -> int {
    return sc.cap
}

/// Returns the non-zero dispose error count from the first `scope_close` call.
pub fn scope_error_count(sc: Scope) -> int {
    return sc.meta[2]
}

impl Scope {
    fn is_closed(self) -> int {
        return scope_is_closed(self)
    }

    fn count(self) -> int {
        return scope_count(self)
    }

    fn cap(self) -> int {
        return scope_cap(self)
    }

    fn error_count(self) -> int {
        return scope_error_count(self)
    }

    fn close(mut self) -> int {
        return scope_close(self)
    }
}
