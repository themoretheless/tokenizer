//! Cranelift native JIT backend for Rush bytecode programs.
//!
//! Compiles eligible statically typed scalar/vector/struct/closure/pipeline
//! functions to native machine code while preserving exact Rush arithmetic,
//! range, cancellation, fuel, recursion-depth, and region-budget semantics.

mod analyze;
mod codegen;

use crate::ops::exact_remainder;
use crate::runtime::builtins::range_bounds;
use crate::{CancellationToken, ExecutionLimits, InlineVec, RuntimeError, Value};
use cranelift_jit::JITModule;
use std::sync::atomic::AtomicBool;
use themoretheless_tokenizer_core::Span;

pub(crate) const ERR_NONE: u32 = 0;
pub(crate) const ERR_FUEL: u32 = 1;
pub(crate) const ERR_CANCELLED: u32 = 2;
pub(crate) const ERR_STACK_OVERFLOW: u32 = 3;
pub(crate) const ERR_DIV_ZERO: u32 = 4;
pub(crate) const ERR_INT_OVERFLOW: u32 = 5;
pub(crate) const ERR_NON_FINITE: u32 = 6;
pub(crate) const ERR_RANGE_ADVANCE: u32 = 7;
pub(crate) const ERR_SHIFT: u32 = 8;
pub(crate) const ERR_NEG_POW: u32 = 9;
pub(crate) const ERR_VEC_NON_FINITE: u32 = 10;
pub(crate) const ERR_MATH_NON_FINITE: u32 = 11;
pub(crate) const ERR_REGION_BUDGET: u32 = 12;
pub(crate) const ERR_COERCE_INT: u32 = 13;
pub(crate) const ERR_RANGE_STEP_ZERO: u32 = 14;
pub(crate) const ERR_RANGE_NON_FINITE: u32 = 15;
pub(crate) const ERR_CLAMP_BOUNDS: u32 = 16;
pub(crate) const ERR_INT_RANGE: u32 = 17;

pub(crate) const INLINE_UPVALUE_CELLS: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum JitReturnType {
    Int,
    Float,
    Bool,
    Null,
    Vec(u8),
}

/// Execution context passed by pointer (`*mut JitCtx`) into all JIT functions.
#[repr(C)]
pub(crate) struct JitCtx {
    pub(crate) fuel: usize,
    pub(crate) cancel_flag: *const AtomicBool,
    pub(crate) depth: usize,
    pub(crate) max_depth: usize,
    pub(crate) error_code: u32,
    pub(crate) error_span_start: u32,
    pub(crate) error_span_end: u32,
    pub(crate) region_budget: usize,
    pub(crate) region_live: usize,
    pub(crate) out_vec: [f64; 4],
    pub(crate) upvalue_bump: usize,
    pub(crate) upvalue_cap: usize,
    pub(crate) upvalue_cells: *mut u64,
    pub(crate) overflow_cells: Vec<Box<[u64]>>,
}

/// A Cranelift-compiled native program backed by an owned `JITModule`.
pub(crate) struct JitProgram {
    // Kept alive so executable JIT memory remains valid for `entry_ptr`.
    _module: JITModule,
    entry_ptr: *const u8,
    return_type: JitReturnType,
}

// SAFETY: Compiled JIT code is immutable read-only machine code referencing only
// pure `extern "C"` helper symbols and the caller-supplied `JitCtx` buffer.
unsafe impl Send for JitProgram {}
unsafe impl Sync for JitProgram {}

impl std::fmt::Debug for JitProgram {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("JitProgram")
            .field("return_type", &self.return_type)
            .finish()
    }
}

impl JitProgram {
    pub(crate) fn compile(entry: &crate::BytecodeFunction) -> Option<Self> {
        let plan = analyze::analyze_program(entry)?;
        codegen::compile_plan(&plan)
    }

    pub(crate) fn execute(
        &self,
        limits: ExecutionLimits,
        cancel: Option<&CancellationToken>,
    ) -> Result<Value<'static>, RuntimeError> {
        let mut inline_cells = [0u64; INLINE_UPVALUE_CELLS];
        let mut ctx = JitCtx {
            fuel: limits.steps,
            cancel_flag: cancel.map_or(std::ptr::null(), CancellationToken::as_atomic_ptr),
            depth: 0,
            max_depth: limits.max_depth.max(1),
            error_code: ERR_NONE,
            error_span_start: 0,
            error_span_end: 0,
            region_budget: usize::MAX,
            region_live: 0,
            out_vec: [0.0; 4],
            upvalue_bump: 0,
            upvalue_cap: INLINE_UPVALUE_CELLS,
            upvalue_cells: inline_cells.as_mut_ptr(),
            overflow_cells: Vec::new(),
        };

        // SAFETY: `entry_ptr` was finalized from `self._module` with the matching
        // `extern "C" fn(*mut JitCtx) -> u64` ABI.
        let raw_ret = unsafe {
            let func: unsafe extern "C" fn(*mut JitCtx) -> u64 =
                std::mem::transmute(self.entry_ptr);
            func(&raw mut ctx)
        };

        if ctx.error_code != ERR_NONE {
            return Err(RuntimeError {
                module: None,
                span: Span::new(ctx.error_span_start as usize, ctx.error_span_end as usize),
                message: error_message(ctx.error_code).into(),
                stack: Vec::new(),
                location: None,
            });
        }

        Ok(match self.return_type {
            JitReturnType::Int => Value::Int(raw_ret as i64),
            JitReturnType::Float => Value::Number(f64::from_bits(raw_ret)),
            JitReturnType::Bool => Value::Bool((raw_ret & 0xFF) != 0),
            JitReturnType::Null => Value::Null,
            JitReturnType::Vec(dim) => {
                Value::Vector(InlineVec::from_raw(dim as usize, ctx.out_vec))
            }
        })
    }
}

fn error_message(code: u32) -> &'static str {
    match code {
        ERR_FUEL => "Execution limit exceeded",
        ERR_CANCELLED => "Execution cancelled",
        ERR_STACK_OVERFLOW => "Call stack overflow",
        ERR_DIV_ZERO => "Division by zero",
        ERR_INT_OVERFLOW => "Integer overflow",
        ERR_NON_FINITE => "Non-finite arithmetic result",
        ERR_RANGE_ADVANCE => "Range cannot advance finitely",
        ERR_SHIFT => "Invalid shift count",
        ERR_NEG_POW => "Negative exponent in integer power",
        ERR_VEC_NON_FINITE => "Non-finite vector result",
        ERR_MATH_NON_FINITE => "Non-finite mathematical result",
        ERR_REGION_BUDGET => "Region cell budget exceeded",
        ERR_COERCE_INT => "Binding value does not match its type annotation",
        ERR_RANGE_STEP_ZERO => "Range step must be nonzero",
        ERR_RANGE_NON_FINITE => "Range arguments must be finite",
        ERR_CLAMP_BOUNDS => "Invalid mathematical arguments",
        ERR_INT_RANGE => "Cannot convert non-finite or out-of-range number to int",
        _ => "JIT runtime error",
    }
}

#[inline]
unsafe fn set_ctx_error(ctx: *mut JitCtx, code: u32, span_s: u32, span_e: u32) {
    // SAFETY: Caller passes a valid mutable `JitCtx` pointer.
    unsafe {
        (*ctx).error_code = code;
        (*ctx).error_span_start = span_s;
        (*ctx).error_span_end = span_e;
    }
}

pub(crate) extern "C" fn rush_jit_fmod(a: f64, b: f64) -> f64 {
    exact_remainder(a, b)
}

pub(crate) extern "C" fn rush_jit_sin(x: f64) -> f64 {
    x.sin()
}

pub(crate) extern "C" fn rush_jit_cos(x: f64) -> f64 {
    x.cos()
}

pub(crate) extern "C" fn rush_jit_powf(a: f64, b: f64) -> f64 {
    a.powf(b)
}

pub(crate) extern "C" fn rush_jit_powi(
    ctx: *mut JitCtx,
    a: i64,
    b: i64,
    span_s: u32,
    span_e: u32,
) -> i64 {
    if b < 0 {
        unsafe { set_ctx_error(ctx, ERR_NEG_POW, span_s, span_e) };
        return 0;
    }
    match u32::try_from(b).ok().and_then(|e| a.checked_pow(e)) {
        Some(v) => v,
        None => {
            unsafe { set_ctx_error(ctx, ERR_INT_OVERFLOW, span_s, span_e) };
            0
        }
    }
}

pub(crate) extern "C" fn rush_jit_range_bounds(
    ctx: *mut JitCtx,
    start: f64,
    end: f64,
    step: f64,
    has_step: u8,
    out_step: *mut f64,
    span_s: u32,
    span_e: u32,
) -> u8 {
    let args_storage;
    let args: &[Value<'_>] = if has_step != 0 {
        args_storage = [
            Value::Number(start),
            Value::Number(end),
            Value::Number(step),
        ];
        &args_storage
    } else {
        args_storage = [Value::Number(start), Value::Number(end), Value::Null];
        &args_storage[..2]
    };
    match range_bounds(args) {
        Ok((_, _, s)) => {
            unsafe { *out_step = s };
            1
        }
        Err(msg) => {
            let code = if msg == "Range step must be nonzero" {
                ERR_RANGE_STEP_ZERO
            } else {
                ERR_RANGE_NON_FINITE
            };
            unsafe { set_ctx_error(ctx, code, span_s, span_e) };
            0
        }
    }
}

pub(crate) extern "C" fn rush_jit_coerce_f64_to_i64(
    ctx: *mut JitCtx,
    x: f64,
    span_s: u32,
    span_e: u32,
) -> i64 {
    if let Some(i) = Value::Number(x).as_exact_i64() {
        i
    } else {
        unsafe { set_ctx_error(ctx, ERR_COERCE_INT, span_s, span_e) };
        0
    }
}

pub(crate) extern "C" fn rush_jit_int_f64_eq(i: i64, f: f64) -> u8 {
    u8::from(crate::runtime::int_f64_eq(i, f))
}

pub(crate) extern "C" fn rush_jit_int_f64_cmp(i: i64, f: f64) -> i8 {
    match crate::runtime::int_f64_cmp(i, f) {
        None => 2, // NaN
        Some(std::cmp::Ordering::Less) => -1,
        Some(std::cmp::Ordering::Equal) => 0,
        Some(std::cmp::Ordering::Greater) => 1,
    }
}

pub(crate) extern "C" fn rush_jit_alloc_cells(ctx: *mut JitCtx, count: usize) -> *mut u64 {
    // SAFETY: `ctx` is a valid mutable pointer for the duration of `execute()`.
    unsafe {
        let ctx_ref = &mut *ctx;
        if ctx_ref.upvalue_bump.saturating_add(count) <= ctx_ref.upvalue_cap {
            let ptr = ctx_ref.upvalue_cells.add(ctx_ref.upvalue_bump);
            ctx_ref.upvalue_bump += count;
            return ptr;
        }
        let alloc_len = count.max(INLINE_UPVALUE_CELLS);
        let mut block = vec![0u64; alloc_len].into_boxed_slice();
        let ptr = block.as_mut_ptr();
        ctx_ref.upvalue_cells = ptr;
        ctx_ref.upvalue_bump = count;
        ctx_ref.upvalue_cap = alloc_len;
        ctx_ref.overflow_cells.push(block);
        ptr
    }
}

#[cfg(test)]
mod diag_tests {
    use super::*;
    #[test]
    fn diag_failing_cases() {
        let cases = [
            (
                "fib",
                "fn fib(n: int) -> int { if n <= 1 { return n }\nreturn fib(n - 1) + fib(n - 2) }\nfib(18)",
            ),
            (
                "dive",
                "fn dive(n: int) -> int { if n <= 0 { return 0i }\nreturn dive(n - 1i) }\ndive(200i)",
            ),
            (
                "make_acc",
                "fn make_acc(init) { mut total = init\nfn inc(delta) { total += delta\nreturn total }\nreturn inc }\nconst c1 = make_acc(10)\nc1(1)",
            ),
            (
                "vec_full",
                "let v1 = vec3(1.0, 2.0, 3.0)\nlet v2 = vec3(4.0, -1.0, 2.0)\nlet v3 = (v1 + v2) * 2.0 - vec3(1.0, 1.0, 1.0)\nlet c = cross(v1, v2)\nlet l = lerp(v1, v2, 0.25)\nlet s = dot(v3, c) + dot(l.xy, vec2(3.0, 4.0)) + l.z\nlet m = clamp(sqrt(if s < 0.0 { -s } else { s }) + smoothstep(0.0, 10.0, 4.5) + deg(90.0), 0.0, 1000.0)\nlet p = range_iter(0, 20) | filter(x => x % 2 == 0) | map(x => x + 1) | sum\nlet cnt = range_iter(0, 20) | filter(x => x % 2 == 0) | count\nm + p + cnt",
            ),
        ];
        for (name, src) in cases {
            let bc = crate::BytecodeProgram::compile(src).unwrap();
            let a = analyze::analyze_program(&bc);
            if a.is_none() {
                eprintln!(
                    "{name}: analyze_program = None\nmain code: {:?}",
                    bc.chunk.code
                );
                for (i, f) in bc.chunk.functions.iter().enumerate() {
                    eprintln!(
                        "  fn[{i}] {:?} upvals={:?} code={:?}",
                        f.name, f.upvalue_descriptors, f.chunk.code
                    );
                }
            } else {
                let p = a.unwrap();
                let c = codegen::compile_plan(&p);
                eprintln!("{name}: compile_plan is_some={}", c.is_some());
            }
        }
    }
}
