// Comprehensive test suite for rush_lifecycle (returns 0 on success, non-zero unique code on failure).

fn near_f(a: float, b: float) -> int {
    let d = a - b
    if d < 0.0 {
        if d > -0.0001 { return 1 }
        return 0
    }
    if d < 0.0001 { return 1 }
    return 0
}

fn str_eq(a: str, b: str) -> int {
    let na = len(a)
    let nb = len(b)
    if na != nb { return 0 }
    mut ba = u8_buf(na + 1)
    mut bb = u8_buf(nb + 1)
    u8_write_str(ba, 0, a)
    u8_write_str(bb, 0, b)
    return u8_eq(ba, 0, bb, 0, na)
}

fn test_once_cell() -> int {
    mut ci = once_cell_new(0)
    if ci.is_init() != 0 { return 101 }
    if ci.get_or(-7) != -7 { return 102 }
    if ci.set(42) != 1 { return 103 }
    if ci.is_init() != 1 { return 104 }
    if ci.set(99) != 0 { return 105 }
    if ci.get_or(-7) != 42 { return 106 }
    if ci.reset(0) != 1 { return 107 }
    if ci.is_init() != 0 { return 108 }
    if ci.reset(0) != 0 { return 109 }
    if ci.set(77) != 1 || ci.get_or(-1) != 77 { return 110 }

    mut cf = once_cell_new(0.0)
    if near_f(cf.get_or(1.25), 1.25) == 0 { return 111 }
    if cf.set(3.5) != 1 || cf.set(9.5) != 0 { return 112 }
    if near_f(cf.get_or(0.0), 3.5) == 0 { return 113 }

    mut cs = once_cell_new("")
    if cs.set("alpha") != 1 || cs.set("beta") != 0 { return 114 }
    if str_eq(cs.get_or("fallback"), "alpha") == 0 { return 115 }
    if cs.reset("") != 1 || cs.is_init() != 0 { return 116 }
    if cs.set("omega") != 1 || str_eq(cs.get_or("fallback"), "omega") == 0 { return 117 }
    return 0
}

struct CountingIntFactory {
    seed: int,
    calls: Mutex<i64_buf>
}

impl LazyInitInt for CountingIntFactory {
    fn init(mut self) -> int {
        let n = self.calls.lock(b => {
            b[0] += 1
            b[0]
        })
        return self.seed + n
    }
}

struct MockIntFactory {
    fixed: int,
    calls: Mutex<i64_buf>
}

impl LazyInitInt for MockIntFactory {
    fn init(mut self) -> int {
        self.calls.lock(b => {
            b[0] += 1
            0
        })
        return self.fixed
    }
}

struct CountingFloatFactory {
    base: float,
    calls: Mutex<i64_buf>
}

impl LazyInitFloat for CountingFloatFactory {
    fn init(mut self) -> float {
        let n = self.calls.lock(b => {
            b[0] += 1
            b[0]
        })
        return self.base + float(n) * 0.5
    }
}

struct CountingStrFactory {
    prefix: str,
    calls: Mutex<i64_buf>
}

impl LazyInitStr for CountingStrFactory {
    fn init(mut self) -> str {
        self.calls.lock(b => {
            b[0] += 1
            0
        })
        return self.prefix
    }
}

fn new_counter_buf() -> Mutex<i64_buf> {
    mut raw = i64_buf(2)
    raw[0] = 0
    raw[1] = 0
    return mutex(raw)
}

fn test_static_lazy() -> int {
    let ci = new_counter_buf()
    mut li = LazyInt<CountingIntFactory> { factory: CountingIntFactory { seed: 40, calls: ci }, value: 0, initialized: 0 }
    if li.is_init() != 0 { return 201 }
    if li.peek_or(-1) != -1 { return 202 }
    if ci.lock(b => b[0]) != 0 { return 203 }

    let v1 = li.get()
    let v2 = li.get()
    if v1 != 41 || v2 != 41 { return 204 }
    if li.is_init() != 1 || li.peek_or(-1) != 41 { return 205 }
    if ci.lock(b => b[0]) != 1 { return 206 }

    if li.reset() != 1 || li.is_init() != 0 { return 207 }
    let v3 = li.get()
    if v3 != 42 || ci.lock(b => b[0]) != 2 { return 208 }

    let cf = new_counter_buf()
    mut lf = LazyFloat<CountingFloatFactory> { factory: CountingFloatFactory { base: 2.0, calls: cf }, value: 0.0, initialized: 0 }
    if near_f(lf.peek_or(-1.0), -1.0) == 0 { return 209 }
    let f1 = lf.get()
    let f2 = lf.get()
    if near_f(f1, 2.5) == 0 || near_f(f2, 2.5) == 0 { return 210 }
    if cf.lock(b => b[0]) != 1 { return 211 }
    lf.reset()
    if near_f(lf.get(), 3.0) == 0 || cf.lock(b => b[0]) != 2 { return 212 }

    let cs = new_counter_buf()
    mut ls = LazyStr<CountingStrFactory> { factory: CountingStrFactory { prefix: "svc-ready", calls: cs }, value: "", initialized: 0 }
    if str_eq(ls.peek_or("cold"), "cold") == 0 { return 213 }
    let s1 = ls.get()
    let s2 = ls.get()
    if str_eq(s1, "svc-ready") == 0 || str_eq(s2, "svc-ready") == 0 { return 214 }
    if cs.lock(b => b[0]) != 1 { return 215 }
    if ls.reset() != 1 || ls.is_init() != 0 { return 216 }
    return 0
}

fn pick_dyn_int(use_mock: int, c_real: Mutex<i64_buf>, c_mock: Mutex<i64_buf>) -> DynLazyInt {
    if use_mock != 0 {
        return dyn_lazy_int(MockIntFactory { fixed: 777, calls: c_mock })
    }
    return dyn_lazy_int(CountingIntFactory { seed: 100, calls: c_real })
}

fn test_dyn_lazy() -> int {
    let c_real = new_counter_buf()
    let c_mock = new_counter_buf()
    mut d_real = pick_dyn_int(0, c_real, c_mock)
    mut d_mock = pick_dyn_int(1, c_real, c_mock)

    if d_real.is_init() != 0 || d_mock.is_init() != 0 { return 301 }
    if d_real.peek_or(-9) != -9 || d_mock.peek_or(-9) != -9 { return 302 }

    if d_real.get() != 101 || d_real.get() != 101 { return 303 }
    if d_mock.get() != 777 || d_mock.get() != 777 { return 304 }
    if c_real.lock(b => b[0]) != 1 || c_mock.lock(b => b[0]) != 1 { return 305 }

    d_real.reset()
    if d_real.get() != 102 || c_real.lock(b => b[0]) != 2 { return 306 }

    let cf = new_counter_buf()
    mut df = dyn_lazy_float(CountingFloatFactory { base: 10.0, calls: cf })
    if near_f(df.get(), 10.5) == 0 || near_f(df.get(), 10.5) == 0 { return 307 }
    if cf.lock(b => b[0]) != 1 { return 308 }

    let cs = new_counter_buf()
    mut ds = dyn_lazy_str(CountingStrFactory { prefix: "dyn-ok", calls: cs })
    if str_eq(ds.get(), "dyn-ok") == 0 || str_eq(ds.get(), "dyn-ok") == 0 { return 309 }
    if cs.lock(b => b[0]) != 1 { return 310 }
    return 0
}

fn test_sync_once_multicore() -> int {
    let cell = sync_once_int_new()
    if cell.is_init() != 0 || cell.init_count() != 0 { return 401 }
    if cell.get_or(-5) != -5 { return 402 }

    let t1 = spawn { cell.get_or_set(55) }
    let t2 = spawn { cell.get_or_set(55) }
    let t3 = spawn { cell.get_or_set(55) }
    let t4 = spawn { cell.get_or_set(55) }
    let sum_t = t1 + t2 + t3 + t4
    if sum_t != 220 { return 403 }

    par_for(0, 64, i => {
        let _v = cell.get_or_set(55)
        0
    })

    if cell.is_init() != 1 || cell.init_count() != 1 { return 404 }
    if cell.get_or(-1) != 55 { return 405 }

    if cell.reset() != 1 || cell.is_init() != 0 { return 406 }
    let c_fac = new_counter_buf()
    let v_fac = sync_once_int_init(cell, CountingIntFactory { seed: 80, calls: c_fac })
    let v_fac2 = sync_once_int_init(cell, CountingIntFactory { seed: 999, calls: c_fac })
    if v_fac != 81 || v_fac2 != 81 { return 407 }
    if c_fac.lock(b => b[0]) != 1 || cell.init_count() != 2 { return 408 }

    let fcell = sync_once_float_new()
    if fcell.is_init() != 0 || near_f(fcell.get_or(1.5), 1.5) == 0 { return 409 }
    let f1 = spawn { fcell.get_or_set(6.25) }
    let f2 = spawn { fcell.get_or_set(6.25) }
    if near_f(f1 + f2, 12.5) == 0 { return 410 }
    if fcell.is_init() != 1 || fcell.init_count() != 1 { return 411 }
    if fcell.reset() != 1 || fcell.is_init() != 0 { return 412 }
    if near_f(fcell.get_or_set(7.5), 7.5) == 0 || fcell.init_count() != 2 { return 413 }
    return 0
}

struct TraceResource {
    id: int,
    fail_code: int,
    trace: Mutex<i64_buf>
}

impl Disposable for TraceResource {
    fn dispose(mut self) -> int {
        self.trace.lock(b => {
            let p = b[0]
            b[p + 1] = self.id
            b[0] = p + 1
            0
        })
        return self.fail_code
    }
}

// Singleton pool state (state[0]=next_tx_id, state[1]=opened_count, state[2]=committed_count)
fn db_pool_state_new() -> Mutex<i64_buf> {
    mut raw = i64_buf(4)
    raw[0] = 100
    raw[1] = 0
    raw[2] = 0
    return mutex(raw)
}

struct TxCommitter {
    pool_state: Mutex<i64_buf>,
    tx_id: int
}

impl Disposable for TxCommitter {
    fn dispose(mut self) -> int {
        self.pool_state.lock(b => {
            b[2] += 1
            0
        })
        return 0
    }
}

struct TxOpener {
    pool_state: Mutex<i64_buf>,
    sc: Scope
}

impl LazyInitInt for TxOpener {
    fn init(mut self) -> int {
        let tx_id = self.pool_state.lock(b => {
            b[0] += 1
            b[1] += 1
            b[0]
        })
        mut sc_ref: Scope = self.sc
        let rc = scope_register(sc_ref, TxCommitter { pool_state: self.pool_state, tx_id: tx_id })
        if rc < 0 { return -1 }
        return tx_id
    }
}

fn service_a_use_tx(mut lazy_tx: LazyInt<TxOpener>) -> int {
    return lazy_tx.get()
}

fn service_b_use_tx(mut lazy_tx: LazyInt<TxOpener>) -> int {
    return lazy_tx.get()
}

fn handle_request(pool_state: Mutex<i64_buf>, perform_write: int) -> int {
    mut sc = scope_new(4)
    mut lazy_tx = LazyInt<TxOpener> { factory: TxOpener { pool_state: pool_state, sc: sc }, value: 0, initialized: 0 }
    mut seen = 0
    if perform_write != 0 {
        let tx1 = service_a_use_tx(lazy_tx)
        let tx2 = service_b_use_tx(lazy_tx)
        if tx1 != tx2 { return -100 }
        seen = tx1
    }
    mut sc_ref: Scope = lazy_tx.factory.sc
    let errs = scope_close(sc_ref)
    if errs != 0 { return -200 }
    return seen
}

fn test_scope_and_di_request() -> int {
    mut raw = i64_buf(16)
    raw[0] = 0
    let trace = mutex(raw)

    mut sc = scope_new(4)
    if sc.cap() != 4 || sc.count() != 0 || sc.is_closed() != 0 { return 501 }

    if scope_register(sc, TraceResource { id: 10, fail_code: 0, trace: trace }) != 1 { return 502 }
    if scope_register(sc, TraceResource { id: 20, fail_code: 1, trace: trace }) != 2 { return 503 }
    if scope_register(sc, TraceResource { id: 30, fail_code: 0, trace: trace }) != 3 { return 504 }
    if sc.count() != 3 { return 505 }

    let errs = scope_close(sc)
    if errs != 1 || sc.is_closed() != 1 || sc.error_count() != 1 { return 506 }

    let order_ok = trace.lock(b => {
        mut ok = 1
        if b[0] != 3 { ok = 0 }
        if b[1] != 30 || b[2] != 20 || b[3] != 10 { ok = 0 }
        ok
    })
    if order_ok == 0 { return 507 }

    // Idempotent second close & closed register rejection
    if sc.close() != 0 { return 508 }
    if trace.lock(b => b[0]) != 3 { return 509 }
    if scope_register(sc, TraceResource { id: 40, fail_code: 0, trace: trace }) != -1 { return 510 }

    // Capacity overflow check
    mut tiny = scope_new(1)
    if scope_register(tiny, TraceResource { id: 50, fail_code: 0, trace: trace }) != 1 { return 511 }
    if scope_register(tiny, TraceResource { id: 60, fail_code: 0, trace: trace }) != -2 { return 512 }
    if tiny.close() != 0 { return 513 }

    // End-to-end DI request flow: Singleton pool_state + Scoped Scope + Lazy Tx
    let pool_state = db_pool_state_new()
    // Case A: read-only request never touches lazy_tx -> 0 opens, 0 commits
    if handle_request(pool_state, 0) != 0 { return 514 }
    if pool_state.lock(b => b[1] + b[2]) != 0 { return 515 }

    // Case B: write request calls lazy_tx.get() across two services -> 1 open (tx_id=101), 1 auto-commit
    if handle_request(pool_state, 1) != 101 { return 516 }
    let pool_ok = pool_state.lock(b => {
        mut ok = 1
        if b[1] != 1 || b[2] != 1 { ok = 0 }
        ok
    })
    if pool_ok == 0 { return 517 }
    return 0
}

fn run_all_tests() -> int {
    mut rc = test_once_cell()
    if rc != 0 { return rc }
    rc = test_static_lazy()
    if rc != 0 { return rc }
    rc = test_dyn_lazy()
    if rc != 0 { return rc }
    rc = test_sync_once_multicore()
    if rc != 0 { return rc }
    rc = test_scope_and_di_request()
    if rc != 0 { return rc }
    return 0
}

run_all_tests()
