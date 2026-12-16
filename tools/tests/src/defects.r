// Automatic defect classification matching Airbug TestOps defect taxonomy.

fn classify_defect(mut r: RunData, idx: int) {
  let st = r.t_status[idx]
  if st == 3 {
    r.t_def_cat[idx] = intern(r, "flaky")
    r.t_def_rule[idx] = intern(r, "passed_on_retry")
    return 1
  }
  if st != 1 { return 0 }
  let out = get_str(r, r.t_output[idx])
  if str_has(out, "[snapshot]") || str_has(out, "snapshot mismatch") {
    r.t_def_cat[idx] = intern(r, "test_bug")
    r.t_def_rule[idx] = intern(r, "snapshot_mismatch")
    return 1
  }
  if str_has(out, "[mock]") || str_has(out, "sequence '") || str_has(out, "unexpected calls") {
    r.t_def_cat[idx] = intern(r, "test_bug")
    r.t_def_rule[idx] = intern(r, "mock_violation")
    return 1
  }
  if str_has(out, "timed out") || str_has(out, "timeout") || str_has(out, "Connection refused") || str_has(out, "errno ") || str_has(out, "cannot start") {
    r.t_def_cat[idx] = intern(r, "infrastructure")
    r.t_def_rule[idx] = intern(r, "env_or_timeout")
    return 1
  }
  if str_has(out, "bench regression") {
    r.t_def_cat[idx] = intern(r, "product_bug")
    r.t_def_rule[idx] = intern(r, "perf_regression")
    return 1
  }
  if str_has(out, "panicked at") || str_has(out, "AssertionError") || str_has(out, "assertion") || str_has(out, "got ") || str_has(out, "expected ") {
    r.t_def_cat[idx] = intern(r, "product_bug")
    r.t_def_rule[idx] = intern(r, "assertion_failed")
    return 1
  }
  r.t_def_cat[idx] = intern(r, "product_bug")
  r.t_def_rule[idx] = intern(r, "nonzero_exit")
  return 1
}

fn classify_all(mut r: RunData) {
  for i in irange(0, r.n_tests) {
    classify_defect(r, i)
  }
}

fn classify_defect_cfg(mut r: RunData, cfg: ExtConfig, idx: int) -> int {
  if r.t_status[idx] == 1 && cfg.defects.n > 0 {
    let out = get_str(r, r.t_output[idx])
    for d in irange(0, cfg.defects.n) {
      let pat = cfg_str(cfg, cfg.defects.d_contains[d])
      if len(pat) > 0 && str_has(out, pat) {
        r.t_def_cat[idx] = intern(r, cfg_str(cfg, cfg.defects.d_category[d]))
        r.t_def_rule[idx] = intern(r, cfg_str(cfg, cfg.defects.d_rule[d]))
        return 1
      }
    }
  }
  return classify_defect(r, idx)
}

fn classify_all_cfg(mut r: RunData, cfg: ExtConfig) {
  for i in irange(0, r.n_tests) {
    classify_defect_cfg(r, cfg, i)
  }
}
