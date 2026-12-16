// Sample native Rush BDN-style benchmark suite for `airbug-rush bench --engine rush`.

fn run_sample_benches() -> int {
  mut s = ab_suite("airbug_bench_sample")
  mut samples = 7
  let runs_env = io_env("AIRBUG_BENCH_RUNS")
  if len(runs_env) > 0 {
    mut parsed = 0
    mut rb = u8_buf(len(runs_env))
    u8_write_str(rb, 0, runs_env)
    for k in irange(0, len(runs_env)) {
      let c = rb[k]
      if c >= 48 && c <= 57 {
        parsed = parsed * 10 + (c - 48)
      }
    }
    if parsed >= 3 { samples = parsed }
  }

  mut b1 = ab_bench_new("sum_loop_1k", 100, samples)
  ab_bench_baseline(b1)
  ab_bench_params(b1, "N=1000")
  ab_bench_category(b1, "cpu")
  ab_bench_alloc(b1, 0)
  mut sink1 = 0
  while ab_bench_next(b1) {
    ab_bench_pause(b1)
    let seed = ab_black_box(1000)
    ab_bench_resume(b1)
    mut acc = 0
    for i in irange(0, seed) { acc += i }
    sink1 += ab_black_box(acc)
  }
  ab_bench_finish(s, b1, 0.0, 25.0)

  mut b2 = ab_bench_new("xor_mix_512", 100, samples)
  ab_bench_params(b2, "N=1000")
  ab_bench_category(b2, "cpu")
  ab_bench_alloc(b2, 64)
  mut sink2 = 0
  while ab_bench_next(b2) {
    mut h = 2166136261
    for i in irange(0, 512) {
      h = (h ^ i) * 16777619
    }
    sink2 += ab_black_box(h)
  }
  ab_bench_finish(s, b2, 0.0, 25.0)
  return ab_black_box(sink1 - sink1 + sink2 - sink2)
}

run_sample_benches()
