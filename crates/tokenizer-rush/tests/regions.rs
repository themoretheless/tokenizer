use themoretheless_tokenizer_rush::{
    CancellationToken, ExecutionLimits, Program, Value, analyze, evaluate, format_source, parse,
};

fn escape_warns(source: &str) -> bool {
    let result = analyze(source);
    assert!(result.is_valid(), "{source}: {:?}", result.diagnostics);
    result.diagnostics.iter().any(|d| d.code == "region-escape")
}

#[test]
fn region_executes_body_and_yields_last_value() {
    assert_eq!(
        evaluate("region scratch { mut t = 40; t + 2 }", 200).unwrap(),
        Value::Number(42.0)
    );
    assert_eq!(
        evaluate("region { 1 + 1 }", 200).unwrap(),
        Value::Number(2.0)
    );
    // Anonymous and named forms both parse.
    assert!(parse("region { 1 }").is_valid());
    assert!(parse("region scratch { 1 }").is_valid());
    assert!(parse("region Scratch { 1 }").is_valid());
}

#[test]
fn region_works_as_both_statement_and_expression() {
    // Region blocks work in expression position (including strict and budgeted forms).
    assert_eq!(
        evaluate("let x = region scratch (64) { mut t = 40; t + 2 }\nx", 400).unwrap(),
        Value::Number(42.0)
    );
    assert_eq!(
        evaluate("let y = strict region (8) { mut t = 10; t * 2 }\ny", 400).unwrap(),
        Value::Number(20.0)
    );
    assert_eq!(
        evaluate("let sum = region { 20 } + region { 22 }\nsum", 400).unwrap(),
        Value::Number(42.0)
    );
    assert_eq!(
        evaluate("(region { 20 } + region { 22 })", 400).unwrap(),
        Value::Number(42.0)
    );
    let formatted = format_source("let x=strict region s (8) { mut t=1\nt }").unwrap();
    assert_eq!(
        formatted,
        "let x = strict region s (8) {\n    mut t = 1;\n    t;\n};\n"
    );
    assert_eq!(format_source(&formatted).unwrap(), formatted);

    // Strict region expressions reject escaping closures unless promote()d.
    let escape = analyze("let f = strict region { mut n = 1; () => n }");
    assert!(!escape.is_valid(), "{:?}", escape.diagnostics);
    assert!(
        escape.diagnostics.iter().any(|d| d.code == "region-escape"),
        "{:?}",
        escape.diagnostics
    );
    let promoted = analyze("let f = strict region { mut n = 1; promote(() => n) }");
    assert!(
        promoted.is_valid() && promoted.diagnostics.is_empty(),
        "{:?}",
        promoted.diagnostics
    );

    // `?` inside an expression-position region propagates cleanly to enclosing try/fn.
    assert_eq!(
        evaluate("try { let v = region { Some(40)? + 2 }; Some(v) }", 400).unwrap(),
        Value::Variant("Some", vec![Value::Number(42.0)])
    );
    assert_eq!(
        evaluate("try { let v = region { None()? + 2 }; Some(v) }", 400).unwrap(),
        Value::Variant("None", vec![])
    );

    assert!(!parse("region").is_valid());
    assert!(!parse("region scratch").is_valid());
    assert!(!parse("let x = region").is_valid());
    assert!(!parse("let x = region scratch").is_valid());
    assert!(analyze("region scratch { let t = 1 }").is_valid());
}

#[test]
fn region_bindings_do_not_leak_but_assigned_outer_cells_survive() {
    let leaked = evaluate("region r { mut tmp = 1 }\ntmp", 200);
    assert!(leaked.is_err(), "{leaked:?}");
    assert_eq!(
        evaluate(
            "mut keep = 0\nregion r { mut tmp = 41\nkeep = tmp + 1 }\nkeep",
            200
        )
        .unwrap(),
        Value::Number(42.0)
    );
}

#[test]
fn values_still_reachable_after_region_are_promoted_to_parent() {
    // A closure capturing a region-local cell escapes: the cell must
    // outlive the region sweep.
    assert_eq!(
        evaluate(
            "mut g = () => 0\nregion r { mut n = 40\ng = () => n += 2 }\ng()\ng()\n",
            400
        )
        .unwrap(),
        Value::Number(44.0)
    );
    // A plain returned value also survives.
    assert_eq!(
        evaluate("mut keep = [0]\nregion r { keep = [1, 2, 3] }\nkeep", 400).unwrap(),
        evaluate("[1, 2, 3]", 100).unwrap()
    );
}

#[test]
fn nested_regions_free_inner_without_touching_outer() {
    assert_eq!(
        evaluate(
            "mut outer_keep = 0\nregion a { mut x = 1\nregion b { mut y = 2\nouter_keep = x + y }\nouter_keep += x * 10 }\nouter_keep",
            400
        )
        .unwrap(),
        Value::Number(13.0)
    );
    // Inner region bindings are gone once the inner region ends.
    assert!(evaluate("region a { region b { mut y = 1 }\nmut z = y }", 200).is_err());
}

#[test]
fn region_sweeps_on_break_continue_and_return() {
    assert_eq!(
        evaluate(
            "mut s = 0\nfor i in range_iter(0, 10) { region r { mut t = i * 2\nif t > 6 { break }\ns += t } }\ns",
            2000
        )
        .unwrap(),
        Value::Number(12.0)
    );
    assert_eq!(
        evaluate(
            "mut s = 0\nfor i in range_iter(0, 5) { region r { if i % 2 == 0 { continue }\ns += i } }\ns",
            2000
        )
        .unwrap(),
        Value::Number(4.0)
    );
    assert_eq!(
        evaluate("fn f() { region r { return 42 }\nreturn 0 }\nf()", 400).unwrap(),
        Value::Number(42.0)
    );
}

#[test]
fn region_cells_are_reused_across_iterations() {
    // 10k iterations each allocating fresh region cells: without the
    // bulk sweep the default cell budget would be exhausted.
    // 2i mod 7 cycles 0,2,4,6,1,3,5 summing to 21 per 7 iterations;
    // 10000 = 1428*7 + 4 -> 1428*21 + (0+2+4+6) = 30000.
    assert_eq!(
        evaluate(
            "mut s = 0\nfor i in range_iter(0, 10000) { region r { mut a = i\nmut b = a * 2\ns += b % 7 } }\ns",
            2_000_000
        )
        .unwrap(),
        Value::Number(30000.0)
    );
}

#[test]
fn formatter_round_trips_regions() {
    let formatted = format_source("region scratch { mut t=1\nt+1 }").unwrap();
    assert_eq!(
        formatted,
        "region scratch {\n    mut t = 1;\n    t + 1;\n}\n"
    );
    assert_eq!(
        format_source(&formatted).unwrap(),
        formatted,
        "not stable: {formatted}"
    );
    let anonymous = format_source("region { 1 }").unwrap();
    assert_eq!(anonymous, "region {\n    1;\n}\n");
    assert_eq!(
        evaluate(&formatted, 200).unwrap(),
        evaluate("region scratch { mut t = 1\nt + 1 }", 200).unwrap()
    );
}

#[test]
fn escape_warnings_fire_on_cell_carrying_values() {
    // Closure capture escaping via an outer binding.
    assert!(escape_warns(
        "mut g = () => 0\nregion r { mut n = 1\ng = () => n += 1 }"
    ));
    // Closure returned out of the region.
    assert!(escape_warns(
        "fn f() { region r { mut n = 1\nreturn () => n } }\nf()"
    ));
    // Values of unknown shape are treated conservatively.
    assert!(escape_warns(
        "fn f(x) { mut out = x\nregion r { mut tmp = x\nout = tmp }\nreturn out }\nf(1)"
    ));
}

#[test]
fn escape_warnings_stay_silent_for_scalars_and_local_data() {
    for source in [
        // Region-local value used locally.
        "region r { mut tmp = 1\ntmp + 1 }",
        // Same-region assignment.
        "region r { mut a = 1\nmut b = 2\na = b }",
        // Outer-to-outer assignment inside a region.
        "mut x = 1\nmut y = 2\nregion r { x = y }",
        // Outer value read inside a region, no assignment.
        "const z = 3\nregion r { mut t = z\nt + 1 }",
        // Return of outer data from inside a region.
        "mut x = 7\nfn f() { region r { return x } }\nf()",
        // Scalar copies never move a cell: no lint.
        "mut keep = 0\nregion r { mut tmp = 1\nkeep = tmp }",
        "mut keep = 0\nregion r { mut tmp = 1\nkeep = tmp + 1 }",
        "fn f() { region r { mut tmp = 1\nreturn tmp } }\nf()",
        // Collections of known scalars are copies too.
        "mut keep = [0]\nregion r { mut tmp = 1\nkeep = [tmp, tmp] }",
    ] {
        let result = analyze(source);
        assert!(
            result.diagnostics.is_empty(),
            "{source}: {:?}",
            result.diagnostics
        );
    }
}

#[test]
fn strict_regions_reject_implicit_escape_and_accept_promote() {
    for source in [
        // Closure capture escapes a cell: hard error in a strict region.
        "mut g = () => 0\nstrict region r { mut n = 1\ng = () => n += 1 }",
        "fn f() { strict region r { mut n = 1\nreturn () => n } }\nf()",
        // Cells of the strict region escape through a lax parent, too.
        "mut g = () => 0\nregion a { strict region b { mut y = 1\ng = () => y } }",
        // Unknown shapes are treated conservatively.
        "fn f(x) { mut out = x\nstrict region r { mut tmp = x\nout = tmp }\nreturn out }\nf(1)",
    ] {
        let result = analyze(source);
        assert!(!result.is_valid(), "accepted: {source}");
        assert!(
            result.diagnostics.iter().any(|d| d.code == "region-escape"),
            "{source}: {:?}",
            result.diagnostics
        );
    }
    for source in [
        // promote(...) is the explicit escape hatch.
        "mut keep = 0\nstrict region r { mut tmp = 41\nkeep = promote(tmp + 1) }",
        "fn f() { strict region r { mut tmp = 1\nreturn promote(tmp) } }\nf()",
        "mut g = () => 0\nstrict region r { mut n = 1\ng = promote(() => n) }",
        // Nothing escapes.
        "strict region r { mut tmp = 1\ntmp + 1 }",
        // Scalar copies are values, not cells: allowed without promote.
        "mut keep = 0\nstrict region r { mut tmp = 41\nkeep = tmp + 1 }",
        "fn f() { strict region r { mut tmp = 1\nreturn tmp } }\nf()",
    ] {
        let result = analyze(source);
        assert!(
            result.is_valid() && result.diagnostics.is_empty(),
            "{source}: {:?}",
            result.diagnostics
        );
    }
    // Only a lax region is crossed by the escaping closure: non-fatal lint.
    let lax = analyze("mut g = () => 0\nregion a { mut x = 1\nstrict region b { g = () => x } }");
    assert!(lax.is_valid(), "{:?}", lax.diagnostics);
    assert!(
        lax.diagnostics.iter().any(|d| d.code == "region-escape"),
        "{:?}",
        lax.diagnostics
    );
}

#[test]
fn promote_is_identity_at_runtime_and_strict_regions_sweep() {
    assert_eq!(
        evaluate(
            "mut keep = 0\nstrict region r { mut tmp = 41\nkeep = promote(tmp + 1) }\nkeep",
            400
        )
        .unwrap(),
        Value::Number(42.0)
    );
    assert_eq!(
        evaluate(
            "fn f() { strict region r { mut tmp = 21\nreturn promote(tmp * 2) } }\nf()",
            400
        )
        .unwrap(),
        Value::Number(42.0)
    );
    // sum of i % 3 over 0..1000: 333 full cycles of 3 plus 0 = 999
    assert_eq!(
        evaluate(
            "mut s = 0\nfor i in range_iter(0, 1000) { strict region r { mut a = i\ns += a % 3 } }\ns",
            500_000
        )
        .unwrap(),
        Value::Number(999.0)
    );
}

#[test]
fn formatter_round_trips_strict_regions() {
    let formatted = format_source("strict region r { mut t=1\nt }").unwrap();
    assert_eq!(formatted, "strict region r {\n    mut t = 1;\n    t;\n}\n");
    assert_eq!(format_source(&formatted).unwrap(), formatted);
    assert!(parse("strict region { 1 }").is_valid());
    assert!(parse("strict region Name { 1 }").is_valid());
}

#[test]
fn region_budget_caps_live_cells() {
    // Within budget.
    assert_eq!(
        evaluate("region r (2) { mut a = 1\nmut b = 2\na + b }", 400).unwrap(),
        Value::Number(3.0)
    );
    // Exceeded by the second cell.
    let failure = evaluate("region r (1) { mut a = 1\nmut b = 2 }", 400).unwrap_err();
    assert_eq!(failure.message, "Region cell budget exceeded");
    // Zero budget allows no cells at all.
    assert!(evaluate("region r (0) { mut a = 1 }", 400).is_err());
}

#[test]
fn region_budget_counts_live_cells_not_total_allocations() {
    // 100 iterations, one scratch cell each: freed cells stop counting.
    assert_eq!(
        evaluate(
            "mut s = 0\nregion r (2) { for i in range_iter(0, 100) { mut t = i\ns += t % 2 } }\ns",
            100_000
        )
        .unwrap(),
        Value::Number(50.0)
    );
    // Budget expression may be computed.
    assert_eq!(
        evaluate("region r (1 + 1) { mut a = 1\nmut b = 2 }", 400).unwrap(),
        Value::Number(2.0)
    );
}

#[test]
fn region_budget_validates_its_expression() {
    for (source, message) in [
        (
            "region r (-1) { 1 }",
            "Region budget must be a non-negative integer",
        ),
        (
            "region r (1.5) { 1 }",
            "Region budget must be a non-negative integer",
        ),
        // Statically known non-numeric budget is rejected by analysis.
        (
            "region r (\"wide\") { 1 }",
            "region-budget: Region budget must be a number",
        ),
    ] {
        let failure = evaluate(source, 400).unwrap_err();
        assert_eq!(failure.message, message, "{source}");
    }
    // Static type check when the budget shape is known to be non-numeric;
    // evaluate() above already fails it through the strict compile pass.
}

#[test]
fn promoted_cells_count_against_the_parent_budget() {
    // The closure escapes inner with its captured cell; outer has room for
    // exactly one live cell (f), so promotion of n overflows it.
    let failure = evaluate(
        "region outer (1) { mut f = () => 0\nregion inner { mut n = 5\nf = promote(() => n) } }",
        400,
    )
    .unwrap_err();
    assert_eq!(failure.message, "Region cell budget exceeded");
    // Same program with headroom runs.
    assert_eq!(
        evaluate(
            "region outer (2) { mut f = () => 0\nregion inner { mut n = 5\nf = promote(() => n) }\nf() }",
            400,
        )
        .unwrap(),
        Value::Number(5.0)
    );
}

#[test]
fn formatter_round_trips_region_budgets() {
    let formatted = format_source("region scratch (64) { 1 }").unwrap();
    assert_eq!(formatted, "region scratch (64) {\n    1;\n}\n");
    assert_eq!(format_source(&formatted).unwrap(), formatted);
    let strict = format_source("strict region (64 + 1) { 1 }").unwrap();
    assert_eq!(strict, "strict region (64 + 1) {\n    1;\n}\n");
    assert!(parse("region (1024) { 1 }").is_valid());
}

mod coroutine_regions {
    use themoretheless_tokenizer_rush::{
        CancellationToken, CoroutineState, ExecutionLimits, Program, Value,
    };
    const LIMITS: ExecutionLimits = ExecutionLimits::new(10_000);

    fn spawn(
        source: &'static str,
        args: &[Value<'static>],
    ) -> (
        themoretheless_tokenizer_rush::ScriptInstance<'static, 'static>,
        themoretheless_tokenizer_rush::CoroutineId,
    ) {
        let program = Program::compile(source).unwrap();
        let token: &'static CancellationToken = Box::leak(Box::new(CancellationToken::default()));
        let mut script = program
            .instantiate(LIMITS, token, &[], &[], &[], &[])
            .unwrap();
        let task = script.spawn_coroutine("work", args, LIMITS).unwrap();
        (script, task)
    }

    #[test]
    fn yield_inside_region_suspends_and_the_region_survives() {
        let (mut script, task) = spawn(
            "fn work() -> number { region r { mut t = 40; yield t; t += 2; yield t }; return 99 }",
            &[],
        );
        assert_eq!(
            script.resume_coroutine(task, LIMITS).unwrap(),
            CoroutineState::Yielded(Value::Number(40.))
        );
        // The region did NOT end at the yield: t keeps its cell and value.
        assert_eq!(
            script.resume_coroutine(task, LIMITS).unwrap(),
            CoroutineState::Yielded(Value::Number(42.))
        );
        assert_eq!(
            script.resume_coroutine(task, LIMITS).unwrap(),
            CoroutineState::Complete(Value::Number(99.))
        );
    }

    #[test]
    fn arena_run_works_in_coroutines_but_its_callback_cannot_suspend() {
        // A non-suspending arena callback runs fine on the frame machine.
        let (mut script, task) = spawn(
            "const a = arena(\"slot\")\nfn body() { mut t = 40\nreturn t + 2 }\nfn work() -> number { mut r = arena_run(a, body)\nyield r\nreturn r }",
            &[],
        );
        assert_eq!(
            script.resume_coroutine(task, LIMITS).unwrap(),
            CoroutineState::Yielded(Value::Number(42.))
        );
        assert_eq!(
            script.resume_coroutine(task, LIMITS).unwrap(),
            CoroutineState::Complete(Value::Number(42.))
        );
        // Like map/filter, arena_run drives its callback synchronously, so a
        // suspending callback is rejected at compile time.
        assert!(
            Program::compile(
                "const a = arena(\"slot\")\nfn body() { yield 1 }\nfn work() { arena_run(a, body) }",
            )
            .is_err()
        );
    }

    #[test]
    fn interleaved_tasks_keep_isolated_region_state() {
        let program = Program::compile(
            "fn work(n: number) -> number { region r { mut t = n; yield t; t += 100; yield t; return t } }",
        )
        .unwrap();
        let token = CancellationToken::default();
        let mut script = program
            .instantiate(LIMITS, &token, &[], &[], &[], &[])
            .unwrap();
        let a = script
            .spawn_coroutine("work", &[Value::Number(1.)], LIMITS)
            .unwrap();
        let b = script
            .spawn_coroutine("work", &[Value::Number(2.)], LIMITS)
            .unwrap();
        assert_eq!(
            script.resume_coroutine(a, LIMITS).unwrap(),
            CoroutineState::Yielded(Value::Number(1.))
        );
        assert_eq!(
            script.resume_coroutine(b, LIMITS).unwrap(),
            CoroutineState::Yielded(Value::Number(2.))
        );
        assert_eq!(
            script.resume_coroutine(a, LIMITS).unwrap(),
            CoroutineState::Yielded(Value::Number(101.))
        );
        assert_eq!(
            script.resume_coroutine(b, LIMITS).unwrap(),
            CoroutineState::Yielded(Value::Number(102.))
        );
        assert_eq!(
            script.resume_coroutine(a, LIMITS).unwrap(),
            CoroutineState::Complete(Value::Number(101.))
        );
        assert_eq!(
            script.resume_coroutine(b, LIMITS).unwrap(),
            CoroutineState::Complete(Value::Number(102.))
        );
    }

    #[test]
    fn break_and_return_inside_region_sweep_while_suspended_loop_lives() {
        let (mut script, task) = spawn(
            "fn work() -> number { mut s = 0; for i in range_iter(0, 10) { region r { mut t = i * 2; if t > 6 { break }; s += t; yield s } }; return s }",
            &[],
        );
        for expected in [0., 2., 6., 12.] {
            assert_eq!(
                script.resume_coroutine(task, LIMITS).unwrap(),
                CoroutineState::Yielded(Value::Number(expected))
            );
        }
        assert_eq!(
            script.resume_coroutine(task, LIMITS).unwrap(),
            CoroutineState::Complete(Value::Number(12.))
        );

        let (mut script, task) = spawn(
            "fn work() -> number { region r { mut t = 1; yield t; return 42 }; return 0 }",
            &[],
        );
        assert_eq!(
            script.resume_coroutine(task, LIMITS).unwrap(),
            CoroutineState::Yielded(Value::Number(1.))
        );
        assert_eq!(
            script.resume_coroutine(task, LIMITS).unwrap(),
            CoroutineState::Complete(Value::Number(42.))
        );
    }

    #[test]
    fn promoted_capture_outlives_the_region_across_suspension() {
        let (mut script, task) = spawn(
            "fn work() -> number { mut g = () => 0; region r { mut n = 10; g = () => n; yield n }; return g() }",
            &[],
        );
        assert_eq!(
            script.resume_coroutine(task, LIMITS).unwrap(),
            CoroutineState::Yielded(Value::Number(10.))
        );
        assert_eq!(
            script.resume_coroutine(task, LIMITS).unwrap(),
            CoroutineState::Complete(Value::Number(10.))
        );
    }

    #[test]
    fn coroutine_regions_feed_the_same_stats() {
        let (mut script, task) = spawn(
            "fn work() -> number { region tick { mut t = 1; yield t; mut u = 2; yield u + t }; return 0 }",
            &[],
        );
        script.resume_coroutine(task, LIMITS).unwrap();
        script.resume_coroutine(task, LIMITS).unwrap();
        let stats = script.region_stats();
        let tick = stats
            .iter()
            .find(|s| s.name.as_deref() == Some("tick"))
            .unwrap_or_else(|| panic!("missing stats: {stats:?}"));
        assert_eq!(tick.entries, 1);
        assert_eq!(tick.allocated, 2);
        assert_eq!(tick.peak_live, 2);
    }

    #[test]
    fn region_budget_is_enforced_inside_coroutines() {
        let (mut script, task) = spawn(
            "fn work() -> number { region r (1) { mut a = 1; mut b = 2; yield a }; return 0 }",
            &[],
        );
        let error = script.resume_coroutine(task, LIMITS).unwrap_err();
        assert!(
            error.message.contains("Region cell budget exceeded"),
            "{:?}",
            error.message
        );
        // The task is terminated and cannot be resumed again.
        assert!(script.resume_coroutine(task, LIMITS).is_err());
    }
}

#[test]
fn region_stats_track_entries_peak_reuse_and_promotion() {
    let program = Program::compile(
        "mut keep = 0\n\
         for i in range_iter(0, 10) { region scratch { mut a = i\nmut b = a * 2\nkeep += b % 5 } }\n\
         region scratch { mut x = 1\nmut y = 2\nmut z = 3 }\n\
         mut g = () => 0\n\
         region lift { mut n = 7\ng = () => n }\n\
         region { mut q = 1 }\n\
         keep",
    )
    .unwrap();
    let token = CancellationToken::default();
    let script = program
        .instantiate(ExecutionLimits::new(100_000), &token, &[], &[], &[], &[])
        .unwrap();
    let stats = script.region_stats();
    let find = |name: Option<&str>| {
        stats
            .iter()
            .find(|s| s.name.as_deref() == name)
            .unwrap_or_else(|| panic!("missing stats for {name:?}: {stats:?}"))
    };
    let scratch = find(Some("scratch"));
    assert_eq!(scratch.entries, 11);
    assert_eq!(scratch.allocated, 23);
    assert_eq!(scratch.peak_live, 3);
    assert!(
        scratch.reused_slots >= 15,
        "expected slot reuse, got {scratch:?}"
    );
    assert_eq!(scratch.promoted, 0);
    let lift = find(Some("lift"));
    assert_eq!(lift.entries, 1);
    assert_eq!(lift.promoted, 1, "captured cell escapes via promotion");
    let anonymous = find(None);
    // One explicit anonymous region plus 10 implicit per-iteration arenas
    // from the for loop; only the explicit one allocated a cell.
    assert_eq!((anonymous.entries, anonymous.allocated), (11, 1));
}

#[test]
fn suggested_budget_gives_power_of_two_headroom() {
    let stats = |peak_live| themoretheless_tokenizer_rush::RegionStats {
        peak_live,
        ..Default::default()
    };
    assert_eq!(stats(0).suggested_budget(), 1);
    assert_eq!(stats(1).suggested_budget(), 2);
    assert_eq!(stats(2).suggested_budget(), 4);
    assert_eq!(stats(3).suggested_budget(), 4);
    assert_eq!(stats(4).suggested_budget(), 8);
    assert_eq!(stats(100).suggested_budget(), 128);
}

#[test]
fn move_takes_value_empties_cell_and_allows_revival() {
    assert_eq!(
        evaluate("mut a = 41\nmut b = move(a)\nb", 200).unwrap(),
        Value::Number(41.0)
    );
    // Reading the emptied binding is rejected statically.
    let failure = evaluate("mut a = 1\nmut b = move(a)\na", 200).unwrap_err();
    assert!(
        failure.message.contains("moved-value"),
        "{:?}",
        failure.message
    );
    // Plain reassignment revives the cell.
    assert_eq!(
        evaluate("mut a = 1\nmut b = move(a)\na = 5\na + b", 200).unwrap(),
        Value::Number(6.0)
    );
    // Capturing closures observe the emptied cell.
    assert_eq!(
        evaluate("mut a = 1\nmut f = () => a\nmut b = move(a)\nf()", 400).unwrap(),
        Value::Null
    );
    // Runtime argument validation.
    assert!(evaluate("mut a = 1\nmove(a, a)", 200).is_err());
    assert!(evaluate("move(1)", 200).is_err());
    assert!(evaluate("move(nope)", 200).is_err());
    let failure = evaluate("const c = 1\nmove(c)", 200).unwrap_err();
    assert!(
        failure.message.contains("move requires a mutable binding"),
        "{:?}",
        failure.message
    );
}

#[test]
fn move_is_checked_statically() {
    for (source, code) in [
        // Read after move.
        ("mut a = 1\nmut b = move(a)\nb + a", "moved-value"),
        // Double move.
        ("mut a = 1\nmut b = move(a)\nmut c = move(a)", "moved-value"),
        // Immutable target.
        ("const a = 1\nmove(a)", "move-immutable"),
        // Not a name.
        ("mut a = 1\nmove(a + 1)", "move-target"),
        // Arity.
        ("mut a = 1\nmove()", "move-arity"),
    ] {
        let result = analyze(source);
        assert!(!result.is_valid(), "accepted: {source}");
        assert!(
            result.diagnostics.iter().any(|d| d.code == code),
            "{source}: {:?}",
            result.diagnostics
        );
    }
    for source in [
        "mut a = 1\nmut b = move(a)\nb",
        // Revival: assign, then read.
        "mut a = 1\nmut b = move(a)\na = 2\nb + a",
    ] {
        let result = analyze(source);
        assert!(
            result.is_valid() && result.diagnostics.is_empty(),
            "{source}: {:?}",
            result.diagnostics
        );
    }
}

#[test]
fn move_is_explicit_relocation_for_regions() {
    // Moving out of a strict region needs no promote wrapper.
    let result = analyze("mut keep = 0\nstrict region r { mut tmp = 1\nkeep = move(tmp) }");
    assert!(
        result.is_valid() && result.diagnostics.is_empty(),
        "{:?}",
        result.diagnostics
    );
    assert_eq!(
        evaluate(
            "mut keep = 0\nstrict region r { mut tmp = 1\nkeep = move(tmp) }\nkeep",
            400
        )
        .unwrap(),
        Value::Number(1.0)
    );
}

#[test]
fn implicit_iteration_regions_promote_escaping_cells() {
    // Closures capturing per-iteration cells survive their iteration:
    // the implicit arena promotes them exactly like an explicit `region`.
    assert_eq!(
        evaluate(
            "mut a = () => 0\nmut b = () => 0\nfor i in range_iter(0, 5) { mut n = i\nif i == 1 { a = () => n }\nif i == 3 { b = () => n } }\na() * 100 + b()",
            2000
        )
        .unwrap(),
        Value::Number(103.0)
    );
    assert_eq!(
        evaluate(
            "mut i = 0\nmut g = () => 0\nwhile i < 3 { mut n = i * 7\ng = () => n\ni += 1 }\ng()",
            2000
        )
        .unwrap(),
        Value::Number(14.0)
    );
    // Iteration scratch stays scratch: 10k iterations with 2 cells each do
    // not exhaust the default cell budget.
    assert_eq!(
        evaluate(
            "mut s = 0\nfor i in range_iter(0, 10000) { mut a = i\nmut b = a * 2\ns += b % 7 }\ns",
            2_000_000
        )
        .unwrap(),
        Value::Number(30000.0)
    );
}

#[test]
fn implicit_call_regions_promote_escaping_cells() {
    // A closure capturing a call-local cell survives the call: the implicit
    // per-call arena promotes it into the caller's region.
    assert_eq!(
        evaluate(
            "fn make() { mut n = 10\nreturn () => n += 1 }\nconst f = make()\nf()\nf()\nf()",
            2000
        )
        .unwrap(),
        Value::Number(13.0)
    );
    // Call scratch stays scratch: 10k calls with 2 local cells each do not
    // exhaust the cell budget.
    assert_eq!(
        evaluate(
            "fn f(x) { mut a = x\nmut b = a * 2\nreturn b % 7 }\nmut s = 0\nfor i in range_iter(0, 10000) { s += f(i) }\ns",
            2_000_000
        )
        .unwrap(),
        Value::Number(30000.0)
    );
    // Recursion still works: each frame gets its own micro-arena.
    assert_eq!(
        evaluate(
            "fn fib(n) { if n < 2 { return n }\nmut l = fib(n - 1)\nmut r = fib(n - 2)\nreturn l + r }\nfib(15)",
            2_000_000
        )
        .unwrap(),
        Value::Number(610.0)
    );
}

#[test]
fn arena_run_executes_callback_inside_a_named_region() {
    // Scratch dies at arena_run exit; escaping closures promote; the
    // callback's return value is the run's value.
    assert_eq!(
        evaluate(
            "const a = arena(\"frame\")\nmut keep = () => 0\nfn body() { mut n = 21\nkeep = () => n\nreturn n * 2 }\nconst r = arena_run(a, body)\nr + keep()",
            2000
        )
        .unwrap(),
        Value::Number(63.0)
    );
    // Stats aggregate under the arena name, including repeated runs.
    assert_eq!(
        evaluate(
            "const a = arena(\"frame\")\nfn body() { mut t = 1\nreturn t }\nfor i in range_iter(0, 3) { arena_run(a, body) }\nconst s = arena_stats(a)\ns.entries",
            2000
        )
        .unwrap(),
        Value::Number(3.0)
    );
}

#[test]
fn arena_budget_is_enforced_across_promotion() {
    // A budgeted arena fails when too many cells stay live...
    assert!(
        evaluate(
            "const a = arena(\"tight\", 1)\nfn body() { mut x = 1\nmut y = 2\nmut z = 3\nreturn null }\narena_run(a, body)",
            2000
        )
        .is_err()
    );
    // ...but cells that die inside the run do not count.
    assert_eq!(
        evaluate(
            "const a = arena(\"tight\", 1)\nfn body() { mut x = 1\nreturn x + 1 }\narena_run(a, body)",
            2000
        )
        .unwrap(),
        Value::Number(2.0)
    );
}

#[test]
fn arena_errors_are_clear() {
    for source in [
        "arena(1)",
        "arena(\"\")",
        "arena(\"a\", -1)",
        "arena_run(1, () => 1)",
        "arena_run(arena(\"a\"), 1)",
        "arena_stats({name: 1})",
    ] {
        assert!(evaluate(source, 200).is_err(), "{source}");
    }
    // A forged descriptor behaves exactly like the real one.
    assert_eq!(
        evaluate(
            "fn body() { mut t = 5\nreturn t }\narena_run({name: \"forged\", budget: null}, body)",
            200
        )
        .unwrap(),
        Value::Number(5.0)
    );
}

#[test]
fn persistent_arena_keeps_survivors_between_runs() {
    // Cells captured by escaping closures stay stamped to the persistent
    // arena and keep their values across separate runs.
    assert_eq!(
        evaluate(
            "const a = arena(\"cache\", null, true)\nmut get = () => 0\nmut bump = () => 0\nfn first() { mut n = 40\nget = () => n\nbump = () => n += 2 }\narena_run(a, first)\nfn second() { return bump() }\narena_run(a, second)\nget()",
            2000
        )
        .unwrap(),
        Value::Number(42.0)
    );
    // Stats expose the parked live count and the accumulated runs.
    assert_eq!(
        evaluate(
            "const a = arena(\"cache\", null, true)\nmut saved = () => 0\nfn first() { mut n = 1\nsaved = () => n }\narena_run(a, first)\nfn scratch() { mut t = 9\nreturn t }\narena_run(a, scratch)\nconst s = arena_stats(a)\ns.entries * 100 + s.live",
            2000
        )
        .unwrap(),
        Value::Number(201.0)
    );
}

#[test]
fn persistent_arena_budget_spans_runs() {
    // One survivor per run; the budget covers the total parked live cells.
    assert!(
        evaluate(
            "const a = arena(\"cache\", 1, true)\nmut saved = [() => 0, () => 0]\nfn first() { mut n = 1\nsaved[0] = () => n }\narena_run(a, first)\nfn second() { mut m = 2\nsaved[1] = () => m }\narena_run(a, second)",
            2000
        )
        .is_err()
    );
    // Scratch dying inside a run never counts against the budget.
    assert_eq!(
        evaluate(
            "const a = arena(\"cache\", 2, true)\nfn work() { mut t = 5\nmut u = 6\nreturn t + u }\narena_run(a, work)\narena_run(a, work)",
            2000
        )
        .unwrap(),
        Value::Number(11.0)
    );
}

#[test]
fn arena_reset_empties_surviving_cells() {
    // After reset, holders of arena cells observe null (like move), and the
    // arena is usable again from scratch.
    assert_eq!(
        evaluate(
            "const a = arena(\"cache\", null, true)\nmut saved = () => 0\nfn first() { mut n = 7\nsaved = () => n }\narena_run(a, first)\narena_reset(a)\nsaved()",
            2000
        )
        .unwrap(),
        Value::Null
    );
    assert_eq!(
        evaluate(
            "const a = arena(\"cache\", null, true)\nmut saved = () => 0\nfn first() { mut n = 7\nsaved = () => n }\narena_run(a, first)\narena_reset(a)\nconst s = arena_stats(a)\ns.live",
            2000
        )
        .unwrap(),
        Value::Number(0.0)
    );
    // Resetting a scratch arena (no parked frame) is a no-op.
    assert_eq!(
        evaluate("const a = arena(\"scratch\")\narena_reset(a)\n1", 200).unwrap(),
        Value::Number(1.0)
    );
}

#[test]
fn strict_scratch_arena_rejects_escaping_cells() {
    // Same code passes without the strict flag...
    assert_eq!(
        evaluate(
            "const a = arena(\"s\")\nmut keep = () => 0\nfn body() { mut n = 7\nkeep = () => n\nreturn 1 }\narena_run(a, body)\nkeep()",
            2000
        )
        .unwrap(),
        Value::Number(7.0)
    );
    // ...but a strict arena fails the run when cells escape it.
    assert!(
        evaluate(
            "const a = arena(\"s\", null, false, true)\nmut keep = () => 0\nfn body() { mut n = 7\nkeep = () => n\nreturn 1 }\narena_run(a, body)",
            2000
        )
        .is_err()
    );
    // Pure scratch still passes under strict.
    assert_eq!(
        evaluate(
            "const a = arena(\"s\", null, false, true)\nfn body() { mut t = 5\nreturn t + 1 }\narena_run(a, body)",
            2000
        )
        .unwrap(),
        Value::Number(6.0)
    );
}

#[test]
fn strict_persistent_arena_rejects_growth() {
    // A strict persistent arena must not grow its parked live cells per run.
    assert!(
        evaluate(
            "const a = arena(\"cache\", null, true, true)\nmut keep = () => 0\nfn body() { mut n = 1\nkeep = () => n }\narena_run(a, body)",
            2000
        )
        .is_err()
    );
    // Reading and mutating existing parked cells is fine; only growth fails.
    assert_eq!(
        evaluate(
            "const a = arena(\"cache\", null, true, true)\nmut get = () => 0\nmut bump = () => 0\nfn first() { mut n = 10\nget = () => n\nbump = () => n += 1 }\nconst lax = arena(\"cache\", null, true)\narena_run(lax, first)\nfn second() { return bump() }\narena_run(a, second)\nget()",
            2000
        )
        .unwrap(),
        Value::Number(11.0)
    );
}

#[test]
fn arena_run_callback_escapes_lint_statically() {
    // A callback whose body stores a captured local into an outer binding
    // leaks cells out of the run: linted at the arena_run site.
    let result = analyze(
        "mut keep = () => 0\nfn body() { mut n = 1\nkeep = () => n }\narena_run(arena(\"s\"), body)",
    );
    assert!(result.is_valid(), "{:?}", result.diagnostics);
    assert!(
        result.diagnostics.iter().any(|d| d.code == "arena-escape"),
        "{:?}",
        result.diagnostics
    );
    // Returning a captured closure leaks just the same.
    let result = analyze("fn body() { mut n = 1\nreturn () => n }\narena_run(arena(\"s\"), body)");
    assert!(
        result.diagnostics.iter().any(|d| d.code == "arena-escape"),
        "{:?}",
        result.diagnostics
    );
    // Scalar copies move freely.
    let result =
        analyze("mut keep = 0\nfn body() { mut n = 1\nkeep = n }\narena_run(arena(\"s\"), body)");
    assert!(
        result.is_valid() && result.diagnostics.is_empty(),
        "{:?}",
        result.diagnostics
    );
    // A statically strict arena literal turns the leak into a hard error.
    let result = analyze(
        "mut keep = () => 0\nfn body() { mut n = 1\nkeep = () => n }\narena_run(arena(\"s\", null, false, true), body)",
    );
    assert!(!result.is_valid(), "{:?}", result.diagnostics);
    assert!(
        result.diagnostics.iter().any(|d| d.code == "arena-escape"),
        "{:?}",
        result.diagnostics
    );
    // Ordinary calls of the same function stay clean: escaping a call region
    // is legitimate there.
    let result = analyze("fn make() { mut n = 1\nreturn () => n }\nconst f = make()");
    assert!(
        result.is_valid() && result.diagnostics.is_empty(),
        "{:?}",
        result.diagnostics
    );
    // Explicit-region escapes inside function bodies still report normally.
    let result =
        analyze("mut keep = () => 0\nfn f() { region r { mut n = 1\nkeep = () => n } }\nf()");
    assert!(
        result.diagnostics.iter().any(|d| d.code == "region-escape"),
        "{:?}",
        result.diagnostics
    );
}

#[test]
fn strict_region_enforced_at_runtime_including_indirect_escapes() {
    // Indirect escape through a helper function bypasses local assignment lint,
    // so runtime strict-region enforcement catches it unless blessed by promote().
    let indirect_fail = evaluate(
        "mut keep = () => 0\nfn leak(cb) { keep = cb }\nstrict region r { mut n = 1\nleak(() => n) }",
        400,
    )
    .unwrap_err();
    assert!(
        indirect_fail.message.contains("strict region"),
        "{indirect_fail:?}"
    );
    assert_eq!(
        evaluate(
            "mut keep = () => 0\nfn leak(cb) { keep = cb }\nstrict region r { mut n = 41\nleak(promote(() => n + 1)) }\nkeep()",
            400,
        )
        .unwrap(),
        Value::Number(42.0)
    );
    // Ephemeral closures inside a strict region do not promote and need no promote().
    assert_eq!(
        evaluate(
            "strict region r { mut tmp = 10\nmap([1, 2], x => x + tmp) | toList }",
            400,
        )
        .unwrap(),
        Value::List(vec![Value::Number(11.0), Value::Number(12.0)])
    );
    // Non-final local closures inside a strict region die before region exit.
    assert_eq!(
        evaluate("strict region r { mut n = 1\nlet f = () => n }\n42", 400).unwrap(),
        Value::Number(42.0)
    );
    // Strict region inside a coroutine also enforces runtime escape checks across yield.
    let program = Program::compile(
        "mut keep = () => 0\nfn leak(cb) { keep = cb }\nfn work() { strict region r { mut t = 1\nyield t\nleak(() => t) } }",
    )
    .unwrap();
    let token = CancellationToken::default();
    let mut script = program
        .instantiate(ExecutionLimits::new(10_000), &token, &[], &[], &[], &[])
        .unwrap();
    let task = script
        .spawn_coroutine("work", &[], ExecutionLimits::new(10_000))
        .unwrap();
    assert_eq!(
        script
            .resume_coroutine(task, ExecutionLimits::new(10_000))
            .unwrap(),
        themoretheless_tokenizer_rush::CoroutineState::Yielded(Value::Number(1.0))
    );
    let err = script
        .resume_coroutine(task, ExecutionLimits::new(10_000))
        .unwrap_err();
    assert!(err.message.contains("strict region"), "{err:?}");
}

#[test]
fn strict_arena_const_aliases_lint_and_reset_preserves_contracts() {
    // Const aliases preserve strictness for static arena-escape diagnostics.
    for source in [
        "const a = arena(\"s\", null, false, true)\nmut keep = () => 0\nfn body() { mut n = 1\nkeep = () => n }\narena_run(a, body)",
        "const a = arena(\"s\", null, false, true)\nconst b = a\nmut keep = () => 0\nfn body() { mut n = 1\nkeep = () => n }\narena_run(b, body)",
    ] {
        let result = analyze(source);
        assert!(!result.is_valid(), "accepted: {source}");
        assert!(
            result.diagnostics.iter().any(|d| d.code == "arena-escape"),
            "{source}: {:?}",
            result.diagnostics
        );
    }

    // arena_reset empties the cell value to null while keeping its ValueType contract.
    assert_eq!(
        evaluate(
            "const a = arena(\"cache\", null, true)\nmut set_ok = () => 0\nfn first() { mut n: int = 7\nset_ok = () => n = 10 }\narena_run(a, first)\narena_reset(a)\nset_ok()",
            1000,
        )
        .unwrap(),
        Value::Int(10)
    );
    assert!(
        evaluate(
            "const a = arena(\"cache\", null, true)\nmut set_bad = () => 0\nfn first() { mut n: int = 7\nset_bad = () => n = 1.5 }\narena_run(a, first)\narena_reset(a)\nset_bad()",
            1000,
        )
        .is_err()
    );
}

#[test]
fn move_analysis_is_flow_sensitive() {
    for valid in [
        // Moving in a diverging branch leaves the binding intact after `if`.
        "fn f(c: bool) { mut x = 10\nif c { let y = move(x)\nreturn y }\nreturn x }\nf(false)",
        // Revival on both branches restores availability after `if`.
        "mut x = 10\nmut y = move(x)\nif true { x = 1 } else { x = 2 }\nx + y",
        // Revival inside a loop before the next iteration.
        "mut a = 1\nfor i in range_iter(0, 3) { mut b = move(a)\na = b + 1 }\na",
        // Moving right before breaking does not affect a next iteration.
        "mut a = 1\nfor i in range_iter(0, 3) { mut b = move(a)\nbreak }\n1",
        // Uncalled function bodies do not taint the enclosing scope.
        "mut a = 1\nfn taker() { return move(a) }\na",
        // Moves inside a transactional `try { ... }` block that can roll back remain valid afterward.
        "mut x = [1]\nlet r = try { let t = move(x)\nlet fail: Option[int] = None()\nSome(fail?) }\nx = x\nx",
    ] {
        let result = analyze(valid);
        assert!(
            result.is_valid() && result.diagnostics.is_empty(),
            "{valid}: {:?}",
            result.diagnostics
        );
    }

    for invalid in [
        // Moved in one non-diverging branch, then read after `if`.
        "mut x = 10\nif true { mut y = move(x) }\nx",
        // RHS of reassignment reads moved `a` before `a` is revived.
        "mut a = 1\nmut b = move(a)\na = a + 1",
        // Field write reads moved root binding.
        "mut r = { x: 1 }\nmut c = move(r)\nr.x = 2",
        // Moved inside loop without revival before next iteration.
        "mut a = 1\nfor i in range_iter(0, 3) { mut b = move(a) }",
        // Moved right before `break`, then read after loop.
        "mut a = 1\nfor i in range_iter(0, 3) { mut b = move(a)\nbreak }\na",
        // Moves inside an infallible `try { ... Some(...) }` stay moved after the block.
        "mut x = [1]\nlet r = try { let t = move(x)\nSome(t) }\nx",
        // Reading a moved binding inside `try { ... }` before rollback still fails analysis.
        "mut x = [1]\nlet r = try { let t = move(x)\nlet u = x\nNone() }",
    ] {
        let result = analyze(invalid);
        assert!(!result.is_valid(), "accepted: {invalid}");
        assert!(
            result.diagnostics.iter().any(|d| d.code == "moved-value"),
            "{invalid}: {:?}",
            result.diagnostics
        );
    }
}

#[cfg(feature = "vm")]
mod bytecode_regions {
    use themoretheless_tokenizer_rush::{BytecodeProgram, Value, evaluate_bytecode};

    #[test]
    fn regions_budgets_and_stats_parity() {
        assert_eq!(
            evaluate_bytecode("let x = region r (64) { mut t = 40; t + 2 }\nx", 400).unwrap(),
            Value::Number(42.0)
        );
        assert_eq!(
            evaluate_bytecode(
                "mut s = 0\nregion r (1) { for i in range_iter(0, 50) { mut t = i\ns += t % 3 } }\ns",
                50_000
            )
            .unwrap(),
            Value::Number(49.0)
        );
        let overflow = evaluate_bytecode("region r (1) { mut a = 1\nmut b = 2 }", 400).unwrap_err();
        assert_eq!(overflow.message, "Region cell budget exceeded");

        let promo_overflow = evaluate_bytecode(
            "region outer (1) { mut f = () => 0\nregion inner { mut n = 5\nf = promote(() => n) } }",
            400,
        )
        .unwrap_err();
        assert_eq!(promo_overflow.message, "Region cell budget exceeded");

        let program = BytecodeProgram::compile(
            "mut g = () => 0\n\
             for i in range_iter(0, 5) { region scratch { mut a = i\nmut b = a * 2 } }\n\
             region lift { mut n = 7\ng = () => n }\n\
             g()",
        )
        .unwrap();
        let mut vm = themoretheless_tokenizer_rush::bytecode::Vm::new(10_000);
        assert_eq!(vm.run(&program.chunk).unwrap(), Value::Number(7.0));
        let stats = vm.region_stats();
        let scratch = stats
            .iter()
            .find(|s| s.name.as_deref() == Some("scratch"))
            .unwrap();
        assert_eq!(scratch.entries, 5);
        assert_eq!(scratch.allocated, 10);
        assert_eq!(scratch.peak_live, 2);
        assert!(scratch.reused_slots >= 8, "{scratch:?}");
        assert_eq!(scratch.promoted, 0);
        let lift = stats
            .iter()
            .find(|s| s.name.as_deref() == Some("lift"))
            .unwrap();
        assert_eq!(lift.promoted, 1);
    }

    #[test]
    fn strict_regions_promote_and_move_in_bytecode() {
        assert!(
            evaluate_bytecode(
                "mut g = () => 0\nstrict region r { mut n = 1\ng = () => n }",
                400,
            )
            .is_err()
        );
        assert!(evaluate_bytecode("let f = strict region { mut n = 1; () => n }", 400).is_err());
        assert!(
            evaluate_bytecode(
                "fn f() { strict region r { mut n = 1\nreturn () => n } }\nf()",
                400,
            )
            .is_err()
        );
        assert!(
            evaluate_bytecode(
                "mut keep = () => 0\nfn leak(cb) { keep = cb }\nstrict region r { mut n = 1\nleak(() => n) }",
                400,
            )
            .is_err()
        );
        assert_eq!(
            evaluate_bytecode(
                "mut g = () => 0\nstrict region r { mut n = 40\ng = promote(() => n += 2) }\ng()\ng()",
                400,
            )
            .unwrap(),
            Value::Number(44.0)
        );
        assert_eq!(
            evaluate_bytecode(
                "mut keep = 0\nstrict region r { mut tmp = 41\nkeep = move(tmp) + 1 }\nkeep",
                400,
            )
            .unwrap(),
            Value::Number(42.0)
        );
        // Closures over a moved upvalue observe null until revived.
        assert_eq!(
            evaluate_bytecode(
                "mut a = 1\nlet get = () => a\nlet take = () => move(a)\nlet v = take()\n[v, get()]",
                400,
            )
            .unwrap(),
            Value::List(vec![Value::Number(1.0), Value::Null])
        );
        // Per-iteration `mut` closure capture isolates cells across loop iterations.
        assert_eq!(
            evaluate_bytecode(
                "mut a = () => 0\nmut b = () => 0\nfor i in range_iter(0, 5) { mut n = i\nif i == 1 { a = () => n }\nif i == 3 { b = () => n } }\na() * 100 + b()",
                2000,
            )
            .unwrap(),
            Value::Number(103.0)
        );
        // `while` loops and `continue` also close per-iteration cells and exit inner regions.
        assert_eq!(
            evaluate_bytecode(
                "mut i = 0\nmut g = () => 0\nregion outer (2) { while i < 4 { i += 1\nif i % 2 == 0 { continue }\nregion inner (1) { mut n = i * 10\ng = () => n } } }\ng()",
                2000,
            )
            .unwrap(),
            Value::Number(30.0)
        );
    }

    #[test]
    fn arenas_and_try_propagate_in_bytecode() {
        assert_eq!(
            evaluate_bytecode(
                "const a = arena(\"frame\")\nmut keep = () => 0\nfn body() { mut n = 21\nkeep = () => n\nreturn n * 2 }\nconst r = arena_run(a, body)\nr + keep()",
                2000,
            )
            .unwrap(),
            Value::Number(63.0)
        );
        assert!(
            evaluate_bytecode(
                "const a = arena(\"s\", null, false, true)\nmut keep = () => 0\nfn body() { mut n = 7\nkeep = () => n\nreturn 1 }\narena_run(a, body)",
                2000,
            )
            .is_err()
        );
        assert_eq!(
            evaluate_bytecode(
                "const a = arena(\"cache\", null, true)\nmut get = () => 0\nmut bump = () => 0\nfn first() { mut n = 40\nget = () => n\nbump = () => n += 2 }\narena_run(a, first)\nfn second() { return bump() }\narena_run(a, second)\nlet before = arena_stats(a).live\narena_reset(a)\n[get(), arena_stats(a).live, before]",
                2000,
            )
            .unwrap(),
            Value::List(vec![Value::Null, Value::Number(0.0), Value::Number(1.0)])
        );
        assert!(
            evaluate_bytecode(
                "const a = arena(\"cache\", null, true, true)\nmut keep = () => 0\nfn body() { mut n = 1\nkeep = () => n }\narena_run(a, body)",
                2000,
            )
            .is_err()
        );
        assert!(
            evaluate_bytecode(
                "fn f() { strict region r { mut n = 1\nlet _ = Err(() => n)?\nreturn Ok(1) } }\nf()",
                400,
            )
            .is_err()
        );
    }
}

#[test]
fn persistent_arena_counts_a_reused_slot_once() {
    assert_eq!(
        evaluate(
            "const a = arena(\"cache\", null, true)\nfn body() {\n    if true:\n        mut first = 1\n    mut second = 2\n    return () => second\n}\nconst keep = arena_run(a, body)\nconst s = arena_stats(a)\n(s.live, s.peak_live, s.allocated, s.reused_slots, keep())",
            10_000
        )
        .unwrap(),
        Value::Tuple(vec![
            Value::Number(1.),
            Value::Number(1.),
            Value::Number(2.),
            Value::Number(1.),
            Value::Number(2.),
        ])
    );
}
