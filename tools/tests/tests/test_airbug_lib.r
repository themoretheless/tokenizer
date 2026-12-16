// Full feature test suite for lib/airbug.r (run via airbug-rush --engine rush or concatenated with lib/airbug.r).

fn run_airbug_lib_tests() -> int {
  mut s = ab_suite("airbug_rush_core")
  ab_meta(s, "TestOps", "CoreLib", "AllFeatures", "critical")
  ab_tag(s, "unit")
  ab_tag(s, "rush")

  // 1. Rich assertions + steps + attachments
  if ab_test(s, "assertions_and_collections") {
    ab_step(s, "scalar comparisons")
    ab_ok(s, "truthy", 1 == 1)
    ab_eq(s, "eq", 42, 42)
    ab_ne(s, "ne", 7, 8)
    ab_lt(s, "lt", 3, 5)
    ab_le(s, "le", 5, 5)
    ab_gt(s, "gt", 9, 4)
    ab_ge(s, "ge", 9, 9)
    ab_approx(s, "approx", 100.005, 100.0, 0.001, 0.01)
    ab_str_eq(s, "str_eq", "airbug", "airbug")
    ab_str_has(s, "str_has", "fast rush runner", "rush")

    ab_step(s, "collection invariants")
    mut a = i64_buf(4)
    mut b = i64_buf(4)
    mut sub = i64_buf(2)
    a[0] = 10; a[1] = 20; a[2] = 30; a[3] = 40
    b[0] = 10; b[1] = 20; b[2] = 30; b[3] = 40
    sub[0] = 20; sub[1] = 40
    ab_buf_eq(s, "buf_eq", a, b)
    ab_sorted(s, "sorted", a)
    ab_unique(s, "unique", a)
    ab_subset(s, "subset", sub, a)
    ab_attach(s, "checked_len", "4")
    ab_end(s)
  }

  // 2. Soft CheckReport (both passing and multi-failure aggregation)
  if ab_test(s, "soft_check_report") {
    mut chk = ab_check_new()
    ab_check_ok(chk, "k1", 1)
    ab_check_eq(chk, "k2", 10, 10)
    ab_check_approx(chk, "k3", 1.01, 1.0, 0.05)
    ab_check_assert(s, chk)

    // Probe failing aggregation on an isolated auxiliary suite
    mut probe = ab_probe("probe_chk")
    mut bad_chk = ab_check_new()
    ab_check_eq(bad_chk, "a", 1, 2)
    ab_check_ok(bad_chk, "b", 0)
    let ok = ab_check_assert(probe, bad_chk)
    ab_eq(s, "probe_chk_rejected", ok, 0)
    ab_eq(s, "probe_chk_failed_flag", probe.cur_fail, 1)
    ab_str_has(s, "probe_chk_count", probe.cur_fail_msg, "CheckReport(2 failed)")
    ab_end(s)
  }

  // 3. Table-driven & matrix case naming
  if ab_test(s, "cases_and_matrix_naming") {
    ab_str_eq(s, "case_name", ab_case_name("parse", 2, "edge"), "parse[2:edge]")
    ab_str_eq(s, "matrix_name", ab_matrix_name("op", "int", "simd"), "op[int,simd]")
    ab_end(s)
  }

  // 4. Seeded RNG + save/restore + boundaries
  if ab_test(s, "seeded_rng_and_boundaries") {
    mut r1 = ab_rng(1337)
    mut r2 = ab_rng(1337)
    ab_eq(s, "deterministic_u64", ab_rng_u64(r1), ab_rng_u64(r2))
    ab_rng_save(r1)
    let v1 = ab_rng_range(r1, 10, 99)
    let f1 = ab_rng_f64(r1)
    ab_ok(s, "f64_unit", f1 >= 0.0 && f1 <= 1.0)
    ab_rng_restore(r1)
    ab_eq(s, "rng_restore", ab_rng_range(r1, 10, 99), v1)
    let bnds = ab_boundaries_i64()
    ab_eq(s, "boundaries_count", len(bnds), 7)
    let picked = ab_rng_choice(r1, bnds)
    ab_ok(s, "picked_ok", picked == picked)
    ab_end(s)
  }

  // 5. Property-based testing + binary shrinking
  if ab_test(s, "property_test_and_shrinking") {
    mut prop_ok = ab_prop(7, 40)
    while ab_prop_next(prop_ok) {
      let x = ab_prop_i64(prop_ok, 0, 50)
      ab_prop_assert(prop_ok, s, x >= 0 && x <= 50, "in_bounds")
    }

    // Verify failing property shrinks x < 25 to minimal counterexample 25
    mut probe = ab_probe("probe_prop")
    mut prop_fail = ab_prop(42, 60)
    while ab_prop_next(prop_fail) {
      let x = ab_prop_i64(prop_fail, 0, 500)
      ab_prop_assert(prop_fail, probe, x < 25, "under_25")
    }
    ab_eq(s, "shrunk_to_25", prop_fail.best_fail, 25)
    ab_eq(s, "probe_marked_failed", probe.cur_fail, 1)
    ab_end(s)
  }

  // 6. Mocks + Captures + returns_seq + Cross-method CallSequence
  if ab_test(s, "mocks_captures_and_call_sequence") {
    mut seq = ab_seq("checkout")
    mut charge = ab_mock(1, "payments.charge")
    mut save = ab_mock(2, "orders.save")
    ab_expect_seq(charge, seq, 1, 0, 100)
    ab_expect_seq(save, seq, 0, 42, 200)
    ab_eq(s, "charge_ret", ab_call_seq(charge, seq, 99), 100)
    ab_eq(s, "save_ret", ab_call_seq(save, seq, 42), 200)
    ab_eq(s, "capture_n", ab_capture_count(charge), 1)
    ab_eq(s, "capture_v", ab_capture_at(charge, 0), 99)
    ab_verify_mock(s, charge)
    ab_verify_mock(s, save)
    ab_verify_seq(s, seq)

    // returns_seq
    mut fetch = ab_mock(3, "kv.fetch")
    mut seq_vals = i64_buf(2)
    seq_vals[0] = 11; seq_vals[1] = 22
    ab_expect(fetch, 7, 0, 2, 2)
    ab_returns_seq(fetch, seq_vals, 2)
    ab_eq(s, "seq_0", ab_call(fetch, 7), 11)
    ab_eq(s, "seq_1", ab_call(fetch, 7), 22)
    ab_verify_mock(s, fetch)

    // Probe out-of-order call rejection
    mut bad_seq = ab_seq("bad_order")
    mut m1 = ab_mock(10, "step1")
    mut m2 = ab_mock(11, "step2")
    ab_expect_seq(m1, bad_seq, 1, 0, 1)
    ab_expect_seq(m2, bad_seq, 1, 0, 2)
    ab_call_seq(m2, bad_seq, 0)
    mut probe = ab_probe("probe_seq")
    ab_eq(s, "seq_rejected", ab_verify_seq(probe, bad_seq), 0)
    ab_str_has(s, "mock_tag", probe.cur_fail_msg, "[mock]")
    ab_end(s)
  }

  // 7. Virtual / Fake Clock
  if ab_test(s, "virtual_clock") {
    mut clk = ab_clock(1000)
    ab_eq(s, "clk_start", ab_clock_now(clk), 1000)
    ab_eq(s, "clk_adv", ab_clock_advance(clk, 250), 1250)
    ab_clock_set(clk, 5000)
    ab_eq(s, "clk_set", ab_clock_now(clk), 5000)
    ab_end(s)
  }

  // 8. Snapshots (written when AIRBUG_UPDATE_SNAPS=1)
  if ab_test(s, "snapshot_baseline") {
    ab_snap(s, "airbug_rush_sample", "header\nrow=1\nstatus=ok\n")
    ab_end(s)
  }

  // 9. Skip reporting
  ab_skip(s, "intentionally_skipped", "demo skip")

  // 10. Built-in micro-benchmark
  if ab_test(s, "builtin_micro_bench") {
    mut bn = ab_bench_new("sum_1k", 200, 9)
    mut sink = 0
    while ab_bench_next(bn) {
      mut acc = 0
      for k in irange(0, 1000) { acc += k }
      sink += acc
    }
    ab_gt(s, "bench_sink", sink, 0)
    ab_bench_finish(s, bn, 0.0, 25.0)
    ab_end(s)
  }

  return ab_finish(s)
}

run_airbug_lib_tests()
