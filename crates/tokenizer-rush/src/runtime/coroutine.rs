//! Cooperative statement continuations. Scheduling and wake requests belong to the host.
use super::*;
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CoroutineId(u64);
impl CoroutineId {
    pub fn get(self) -> u64 {
        self.0
    }
}

fn next_coroutine_id(span: Span) -> Result<CoroutineId> {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.try_update(Ordering::Relaxed, Ordering::Relaxed, |id| id.checked_add(1))
        .map(CoroutineId)
        .map_err(|_| RuntimeError {
            module: None,
            span,
            message: "Coroutine IDs exhausted".into(),
            stack: Vec::new(),
            location: None,
        })
}

#[derive(Clone, Debug, PartialEq)]
pub enum CoroutineState<'s> {
    Yielded(Value<'s>),
    Complete(Value<'s>),
}

pub(super) enum Frame<'s> {
    Block {
        statements: Rc<Vec<Stmt<'s>>>,
        next: usize,
        environment: Environment<'s>,
    },
    While {
        condition: Expr<'s>,
        body: Rc<Vec<Stmt<'s>>>,
        environment: Environment<'s>,
    },
    For {
        binding: Name<'s>,
        body: Rc<Vec<Stmt<'s>>>,
        cursor: SequenceCursor<'s>,
        environment: Environment<'s>,
    },
    /// Marker below a region body block: when it surfaces, the region exits.
    /// Survives suspension, so the sweep waits for the coroutine to finish
    /// the region instead of ending it at the first yield.
    Region { region: u32, span: Span },
    /// Marker below a `let ... else` fallback block: errors if the block falls through.
    LetElseFallback { span: Span },
}
impl<'s> Frame<'s> {
    pub(super) fn environment(&self) -> Option<&Environment<'s>> {
        match self {
            Self::Block { environment, .. }
            | Self::While { environment, .. }
            | Self::For { environment, .. } => Some(environment),
            Self::Region { .. } | Self::LetElseFallback { .. } => None,
        }
    }
    pub(super) fn sequence(&self) -> Option<&Rc<Sequence<'s>>> {
        if let Self::For { cursor, .. } = self {
            Some(&cursor.sequence)
        } else {
            None
        }
    }
}
pub(super) struct Coroutine<'s> {
    pub(super) function: Rc<Closure<'s>>,
    pub(super) frames: Vec<Frame<'s>>,
    /// Region frames parked while the task is suspended at a yield.
    pub(super) regions: Vec<RegionFrame>,
    /// Result of an awaited task, delivered by the scheduler on wake; the
    /// suspended await statement consumes it instead of re-evaluating.
    pub(super) pending_wake: Option<Value<'s>>,
    /// Partial results accumulated while suspended at `await task_all([...])`.
    pub(super) pending_all: Vec<Option<Value<'s>>>,
    /// Set when the task suspended at an `await` (not a plain `yield`):
    /// the scheduler must deliver a wake value (task result or null).
    pub(super) expects_wake: bool,
}
impl<'s> Coroutine<'s> {
    fn push(&mut self, frame: Frame<'s>, runtime: &Runtime<'_, 's>, span: Span) -> Result<()> {
        if self.frames.len() >= runtime.max_depth {
            return runtime.error(span, "Coroutine frame limit exceeded");
        }
        self.frames.push(frame);
        Ok(())
    }
    fn loop_control(
        &mut self,
        leave: bool,
        runtime: &mut Runtime<'_, 's>,
        span: Span,
    ) -> Result<()> {
        while let Some(frame) = self.frames.last() {
            if matches!(frame, Frame::While { .. } | Frame::For { .. }) {
                if leave {
                    self.frames.pop();
                }
                return Ok(());
            }
            let frame = self.frames.pop().unwrap();
            if let Frame::Region { region, span } = frame {
                runtime.exit_region(region, span)?;
            }
        }
        runtime.error(span, "Coroutine loop control has no enclosing loop")
    }
    /// Pop all remaining frames on return, sweeping any regions they opened.
    fn unwind(&mut self, runtime: &mut Runtime<'_, 's>) -> Result<()> {
        while let Some(frame) = self.frames.pop() {
            if let Frame::Region { region, span } = frame {
                runtime.exit_region(region, span)?;
            }
        }
        Ok(())
    }
    fn advance(&mut self, runtime: &mut Runtime<'_, 's>, span: Span) -> Result<CoroutineState<'s>> {
        self.expects_wake = false;
        loop {
            runtime.charge(1, span)?;
            let Some(frame) = self.frames.last_mut() else {
                return Ok(CoroutineState::Complete(Value::Null));
            };
            match frame {
                Frame::Region { region, span } => {
                    let (region, span) = (*region, *span);
                    runtime.exit_region(region, span)?;
                    self.frames.pop();
                    continue;
                }
                Frame::LetElseFallback { span } => {
                    let span = *span;
                    self.frames.pop();
                    return runtime.error(span, "let-else fallback block did not diverge");
                }
                Frame::While {
                    condition,
                    body,
                    environment,
                } => {
                    let value = runtime.expr(condition, environment)?;
                    let Value::Bool(enter) = value else {
                        return runtime.error(condition.span, "Condition must be boolean");
                    };
                    if enter {
                        // Implicit per-iteration arena, swept when the pushed
                        // body block finishes (or the task unwinds).
                        let statements = body.clone();
                        let body_environment = environment
                            .try_clone()
                            .map_err(|e| runtime.environment_error(span, e))?;
                        let region = runtime.enter_region(None, None);
                        self.push(Frame::Region { region, span }, runtime, span)?;
                        let frame = Frame::Block {
                            statements,
                            next: 0,
                            environment: body_environment,
                        };
                        self.push(frame, runtime, span)?;
                    } else {
                        self.frames.pop();
                    }
                    continue;
                }
                Frame::For {
                    binding,
                    body,
                    cursor,
                    environment,
                } => {
                    if let Some(value) = runtime.sequence_next(cursor, span)? {
                        let mut body_environment = environment
                            .try_clone()
                            .map_err(|e| runtime.environment_error(span, e))?;
                        body_environment
                            .insert(binding.text, value)
                            .map_err(|e| runtime.environment_error(span, e))?;
                        let statements = body.clone();
                        let region = runtime.enter_region(None, None);
                        self.push(Frame::Region { region, span }, runtime, span)?;
                        let frame = Frame::Block {
                            statements,
                            next: 0,
                            environment: body_environment,
                        };
                        self.push(frame, runtime, span)?;
                    } else {
                        self.frames.pop();
                    }
                    continue;
                }
                Frame::Block {
                    statements,
                    next,
                    environment,
                } => {
                    // Keep the code alive independently of the frame stack. Executing a
                    // statement can push/pop frames; only the Rc is copied, not its AST.
                    let code = statements.clone();
                    if *next == 0 && !code.is_empty() {
                        runtime.hoist_scope_declarations(&code, environment, true)?;
                    }
                    let Some(statement) = code.get(*next) else {
                        self.frames.pop();
                        runtime.reclaim_cells();
                        continue;
                    };
                    // Await statements suspend *before* consuming the
                    // statement: on wake the scheduler-delivered value
                    // completes it (binding, return or discard).
                    enum AwaitForm {
                        Statement,
                        Declare,
                        Destructure,
                        LetElse,
                        Return,
                    }
                    let await_form = match &statement.kind {
                        StmtKind::Expr(expression)
                        | StmtKind::Declaration {
                            value: expression, ..
                        }
                        | StmtKind::Destructure {
                            value: expression, ..
                        }
                        | StmtKind::LetElse {
                            value: expression, ..
                        }
                        | StmtKind::Return(Some(expression)) => match &expression.kind {
                            ExprKind::Await(operand) => Some((
                                match &statement.kind {
                                    StmtKind::Expr(_) => AwaitForm::Statement,
                                    StmtKind::Declaration { .. } => AwaitForm::Declare,
                                    StmtKind::Destructure { .. } => AwaitForm::Destructure,
                                    StmtKind::LetElse { .. } => AwaitForm::LetElse,
                                    _ => AwaitForm::Return,
                                },
                                operand,
                            )),
                            _ => None,
                        },
                        _ => None,
                    };
                    if let Some((form, operand)) = await_form {
                        let resolved = if let Some(value) = self.pending_wake.take() {
                            value
                        } else {
                            let value = runtime.expr(operand, environment)?;
                            let suspends = matches!(
                                &value,
                                Value::Task(_) | Value::Variant("TaskAll" | "TaskRace", _)
                            ) || matches!(&value, Value::UserData(data) if data.type_name.ends_with("::Wait"));
                            if suspends {
                                self.expects_wake = true;
                                return Ok(CoroutineState::Yielded(value));
                            }
                            value
                        };
                        match form {
                            AwaitForm::Statement => {
                                *next += 1;
                            }
                            AwaitForm::Declare => {
                                let StmtKind::Declaration {
                                    name,
                                    constant,
                                    ty,
                                    constraint,
                                    ..
                                } = &statement.kind
                                else {
                                    unreachable!("await declaration")
                                };
                                runtime.bind_declaration_value(
                                    name,
                                    *constant,
                                    ty.as_ref(),
                                    resolved,
                                    statement.span,
                                    environment,
                                )?;
                                if let Some(constraint) = constraint {
                                    runtime.check_where_constraint(
                                        constraint,
                                        environment,
                                        &format!(
                                            "Parameter '{}' violates where constraint",
                                            name.text
                                        ),
                                    )?;
                                }
                                *next += 1;
                            }
                            AwaitForm::Destructure => {
                                let StmtKind::Destructure { pattern, .. } = &statement.kind else {
                                    unreachable!("await destructure")
                                };
                                runtime.bind_pattern(pattern, &resolved, environment)?;
                                *next += 1;
                            }
                            AwaitForm::LetElse => {
                                let StmtKind::LetElse {
                                    pattern,
                                    else_block,
                                    ..
                                } = &statement.kind
                                else {
                                    unreachable!("await let-else")
                                };
                                let mut candidate = environment
                                    .try_clone()
                                    .map_err(|e| runtime.environment_error(statement.span, e))?;
                                *next += 1;
                                if runtime.match_value(pattern, &resolved, &mut candidate)? {
                                    *environment = candidate;
                                    if code[*next..]
                                        .iter()
                                        .any(|s| matches!(s.kind, StmtKind::Function { .. }))
                                    {
                                        runtime.hoist_scope_functions(&code, environment)?;
                                    }
                                } else {
                                    drop(candidate);
                                    let else_env = environment.try_clone().map_err(|e| {
                                        runtime.environment_error(statement.span, e)
                                    })?;
                                    self.push(
                                        Frame::LetElseFallback {
                                            span: else_block.span,
                                        },
                                        runtime,
                                        statement.span,
                                    )?;
                                    self.push(
                                        Frame::Block {
                                            statements: else_block.stmts.clone(),
                                            next: 0,
                                            environment: else_env,
                                        },
                                        runtime,
                                        statement.span,
                                    )?;
                                }
                            }
                            AwaitForm::Return => {
                                self.unwind(runtime)?;
                                return Ok(CoroutineState::Complete(resolved));
                            }
                        }
                        continue;
                    }
                    *next += 1;
                    match &statement.kind {
                        StmtKind::Struct { .. }
                        | StmtKind::Enum { .. }
                        | StmtKind::Function { .. } => {
                            runtime.charge(1, statement.span)?;
                        }
                        StmtKind::Yield(expression) => {
                            let value = runtime.expr(expression, environment)?;
                            return Ok(CoroutineState::Yielded(value));
                        }
                        StmtKind::LetElse {
                            pattern,
                            value,
                            else_block,
                        } => {
                            let scrutinee = runtime.expr(value, environment)?;
                            let mut candidate = environment
                                .try_clone()
                                .map_err(|e| runtime.environment_error(statement.span, e))?;
                            if runtime.match_value(pattern, &scrutinee, &mut candidate)? {
                                *environment = candidate;
                                if code[*next..]
                                    .iter()
                                    .any(|s| matches!(s.kind, StmtKind::Function { .. }))
                                {
                                    runtime.hoist_scope_functions(&code, environment)?;
                                }
                            } else {
                                drop(candidate);
                                let else_env = environment
                                    .try_clone()
                                    .map_err(|e| runtime.environment_error(statement.span, e))?;
                                self.push(
                                    Frame::LetElseFallback {
                                        span: else_block.span,
                                    },
                                    runtime,
                                    statement.span,
                                )?;
                                self.push(
                                    Frame::Block {
                                        statements: else_block.stmts.clone(),
                                        next: 0,
                                        environment: else_env,
                                    },
                                    runtime,
                                    statement.span,
                                )?;
                            }
                        }
                        StmtKind::If {
                            condition,
                            then_block,
                            else_block,
                        } => {
                            let Value::Bool(condition) = runtime.expr(condition, environment)?
                            else {
                                return runtime.error(statement.span, "Condition must be boolean");
                            };
                            if let Some(block) = if condition {
                                Some(then_block)
                            } else {
                                else_block.as_ref()
                            } {
                                let frame = Frame::Block {
                                    statements: block.stmts.clone(),
                                    next: 0,
                                    environment: environment
                                        .try_clone()
                                        .map_err(|e| runtime.environment_error(span, e))?,
                                };
                                self.push(frame, runtime, statement.span)?;
                            }
                        }
                        StmtKind::IfLet {
                            pattern,
                            value,
                            then_block,
                            else_block,
                        } => {
                            let scrutinee = runtime.expr(value, environment)?;
                            let mut then_env = environment
                                .try_clone()
                                .map_err(|e| runtime.environment_error(statement.span, e))?;
                            if runtime.match_value(pattern, &scrutinee, &mut then_env)? {
                                let frame = Frame::Block {
                                    statements: then_block.stmts.clone(),
                                    next: 0,
                                    environment: then_env,
                                };
                                self.push(frame, runtime, statement.span)?;
                            } else {
                                drop(then_env);
                                if let Some(block) = else_block {
                                    let frame = Frame::Block {
                                        statements: block.stmts.clone(),
                                        next: 0,
                                        environment: environment
                                            .try_clone()
                                            .map_err(|e| runtime.environment_error(span, e))?,
                                    };
                                    self.push(frame, runtime, statement.span)?;
                                }
                            }
                        }
                        StmtKind::While { condition, body } => {
                            let frame = Frame::While {
                                condition: condition.clone(),
                                body: body.stmts.clone(),
                                environment: environment
                                    .try_clone()
                                    .map_err(|e| runtime.environment_error(span, e))?,
                            };
                            self.push(frame, runtime, statement.span)?;
                        }
                        StmtKind::For {
                            binding,
                            iterable,
                            body,
                        } => {
                            let value = runtime.expr(iterable, environment)?;
                            let cursor = runtime.sequence_cursor(value, iterable.span)?;
                            let frame = Frame::For {
                                binding: binding.clone(),
                                body: body.stmts.clone(),
                                cursor,
                                environment: environment
                                    .try_clone()
                                    .map_err(|e| runtime.environment_error(span, e))?,
                            };
                            self.push(frame, runtime, statement.span)?;
                        }
                        StmtKind::Break => self.loop_control(true, runtime, statement.span)?,
                        StmtKind::Continue => self.loop_control(false, runtime, statement.span)?,
                        StmtKind::Region {
                            name,
                            strict,
                            budget,
                            body,
                        } => {
                            let budget =
                                runtime.eval_region_budget(budget.as_ref(), environment)?;
                            let region_name = name.as_ref().map(|name| name.text);
                            let body_environment = environment
                                .try_clone()
                                .map_err(|e| runtime.environment_error(statement.span, e))?;
                            let body_statements = body.stmts.clone();
                            let span = statement.span;
                            let region =
                                runtime.enter_region_full(budget, region_name, *strict, false);
                            self.push(Frame::Region { region, span }, runtime, span)?;
                            let frame = Frame::Block {
                                statements: body_statements,
                                next: 0,
                                environment: body_environment,
                            };
                            self.push(frame, runtime, span)?;
                        }
                        _ => {
                            let (value, flow) =
                                runtime.statements(std::slice::from_ref(statement), environment)?;
                            if matches!(
                                statement.kind,
                                StmtKind::Import(_)
                                    | StmtKind::Destructure { .. }
                                    | StmtKind::Declaration { .. }
                            ) && code[*next..]
                                .iter()
                                .any(|s| matches!(s.kind, StmtKind::Function { .. }))
                            {
                                runtime.hoist_scope_functions(&code, environment)?;
                            }
                            if flow == Flow::Return {
                                self.unwind(runtime)?;
                                return Ok(CoroutineState::Complete(value));
                            }
                        }
                    }
                }
            }
        }
    }
}
impl<'s> Runtime<'_, 's> {
    /// Calling an async function or closure registers a task without running
    /// its body and returns the opaque handle to the caller. The task starts
    /// when the host resumes it or the scheduler adopts the handle.
    pub(super) fn spawn_async_task(
        &mut self,
        function: Rc<Closure<'s>>,
        arguments: &[Value<'s>],
        span: Span,
    ) -> Result<Value<'s>> {
        let statements = match &*function.body {
            FunctionBody::Block(body) => body.stmts.clone(),
            FunctionBody::Expression(body) => Rc::new(vec![Stmt {
                span: body.span,
                kind: StmtKind::Return(Some(body.clone())),
            }]),
            FunctionBody::Constructor { .. } => {
                return self.error(span, "Async task requires a function body");
            }
        };
        let mut environment = Environment::child(function.environment.clone());
        for sib in function.siblings.iter() {
            if sib.name == function.name {
                continue;
            }
            if let Some(sib_name) = sib.name {
                let mut bound = sib.clone();
                bound.siblings = function.siblings.clone();
                environment
                    .insert(sib_name, Value::Function(Rc::new(bound)))
                    .map_err(|e| self.environment_error(span, e))?;
            }
        }
        if let Some(name) = function.name {
            environment
                .insert(name, Value::Function(function.clone()))
                .map_err(|e| self.environment_error(span, e))?;
        }
        for ((parameter, ty), value) in function
            .parameters
            .iter()
            .zip(&function.parameter_types)
            .zip(arguments)
        {
            self.host_value_size(value, span, 0)?;
            let coerced = ty
                .as_ref()
                .map_or_else(|| value.clone(), |t| value.clone().coerce_for_type(t));
            self.bind_pattern(parameter, &coerced, &mut environment)?;
        }
        let frames = vec![Frame::Block {
            statements,
            next: 0,
            environment,
        }];
        let id = next_coroutine_id(span)?;
        self.coroutines.insert(
            id,
            Coroutine {
                function,
                frames,
                regions: Vec::new(),
                pending_wake: None,
                pending_all: Vec::new(),
                expects_wake: false,
            },
        );
        if let Some(frame) = self.tx_stack.last_mut() {
            frame.spawned_coroutines.push(id);
        }
        Ok(Value::Task(id))
    }
}

impl<'a, 's> ScriptInstance<'a, 's> {
    pub(super) fn coroutine_limits(&mut self, limits: ExecutionLimits) -> Result<()> {
        if limits.max_depth > 64 {
            return self
                .runtime
                .error(self.span, "Maximum evaluation depth cannot exceed 64");
        }
        self.runtime.remaining = limits.steps;
        self.runtime.max_depth = limits.max_depth;
        self.runtime.max_collection_items = limits.max_collection_items;
        self.runtime.max_string_bytes = limits.max_string_bytes;
        self.runtime.use_vm = limits.use_vm;
        self.runtime
            .memory
            .set_limits(limits.max_heap_bytes, limits.max_allocated_bytes);
        if self.runtime.cancellation.is_cancelled() {
            self.runtime.coroutines.clear();
            self.runtime.reclaim_cells();
        }
        self.runtime.check(self.span)
    }
    /// Register a named function without running its body. Resume explicitly to execute it.
    pub fn spawn_coroutine(
        &mut self,
        name: &str,
        arguments: &[Value<'s>],
        limits: ExecutionLimits,
    ) -> Result<CoroutineId> {
        self.coroutine_limits(limits)?;
        let Some(Value::Function(function)) = self.get(name) else {
            return self
                .runtime
                .error(self.span, "Coroutine requires a Rush function");
        };
        let FunctionBody::Block(body) = &*function.body else {
            return self
                .runtime
                .error(self.span, "Coroutine requires a named function body");
        };
        if arguments.len() != function.parameters.len() {
            return self.runtime.error(self.span, "Incorrect argument count");
        }
        if function
            .parameter_types
            .iter()
            .zip(arguments)
            .any(|(ty, value)| ty.as_ref().is_some_and(|ty| !ty.accepts(value)))
        {
            return self
                .runtime
                .error(self.span, "Argument does not match its type annotation");
        };
        let mut environment = Environment::child(function.environment.clone());
        for sib in function.siblings.iter() {
            if sib.name == function.name {
                continue;
            }
            if let Some(sib_name) = sib.name {
                let mut bound = sib.clone();
                bound.siblings = function.siblings.clone();
                environment
                    .insert(sib_name, Value::Function(Rc::new(bound)))
                    .map_err(|e| self.runtime.environment_error(self.span, e))?;
            }
        }
        if let Some(name) = function.name {
            environment
                .insert(name, Value::Function(function.clone()))
                .map_err(|e| self.runtime.environment_error(self.span, e))?;
        }
        for ((parameter, ty), value) in function
            .parameters
            .iter()
            .zip(&function.parameter_types)
            .zip(arguments)
        {
            self.runtime.host_value_size(value, self.span, 0)?;
            let coerced = ty
                .as_ref()
                .map_or_else(|| value.clone(), |t| value.clone().coerce_for_type(t));
            self.runtime
                .bind_pattern(parameter, &coerced, &mut environment)?;
        }
        let frames = vec![Frame::Block {
            statements: body.stmts.clone(),
            next: 0,
            environment,
        }];
        let id = next_coroutine_id(self.span)?;
        self.runtime.coroutines.insert(
            id,
            Coroutine {
                function,
                frames,
                regions: Vec::new(),
                pending_wake: None,
                pending_all: Vec::new(),
                expects_wake: false,
            },
        );
        if let Err(error) = self.enforce_memory_limit() {
            self.runtime.coroutines.remove(&id);
            self.runtime.reclaim_cells();
            return Err(error);
        }
        Ok(id)
    }
    /// Run until the next yield or return with fresh limits. Errors terminate the task.
    pub fn resume_coroutine(
        &mut self,
        id: CoroutineId,
        limits: ExecutionLimits,
    ) -> Result<CoroutineState<'s>> {
        self.coroutine_limits(limits)?;
        let Some(mut task) = self.runtime.coroutines.remove(&id) else {
            return self.runtime.error(self.span, "Coroutine is not active");
        };
        // Host-driven resume without a scheduler-provided wake value delivers
        // null, matching emit(name) without an explicit event payload.
        if task.expects_wake && task.pending_wake.is_none() {
            task.pending_wake = Some(Value::Null);
        }
        let previous_module = self.runtime.module;
        let previous_source = self.runtime.current_source;
        let previous_references = std::mem::replace(
            &mut self.runtime.current_references,
            task.function.references.clone(),
        );
        self.runtime.module = task.function.module;
        self.runtime.current_source = task.function.source;
        // A coroutine that yielded inside a region parked its frames here;
        // restore them so allocations land in the right arena again.
        let region_base = self.runtime.region_stack.len();
        self.runtime
            .restore_regions(std::mem::take(&mut task.regions));
        let result = task.advance(&mut self.runtime, self.span);
        let result = if result.is_err() {
            if let Some(value) = self.runtime.early_return.take() {
                Ok(CoroutineState::Complete(value))
            } else {
                result
            }
        } else {
            result
        };
        if matches!(result, Ok(CoroutineState::Yielded(_))) {
            // Suspended inside regions: park their frames with the task.
            task.regions = self.runtime.take_regions_above(region_base);
        } else {
            // Completed or terminated: no region of this task may linger.
            self.runtime.truncate_regions(region_base);
        }
        let result = match result {
            Ok(CoroutineState::Complete(value)) => {
                if task
                    .function
                    .result_type
                    .as_ref()
                    .is_some_and(|ty| !ty.accepts(&value))
                {
                    self.runtime
                        .error(self.span, "Return value does not match its type annotation")
                } else {
                    let value = match task.function.result_type.as_ref() {
                        Some(ty) => value.coerce_for_type(ty),
                        None => value,
                    };
                    Ok(CoroutineState::Complete(value))
                }
            }
            result => result,
        };
        let function_span = match &*task.function.body {
            FunctionBody::Block(body) => body.span,
            _ => self.span,
        };
        let result = result.map_err(|error| {
            self.runtime.call_error(
                error,
                task.function.name.unwrap_or("<lambda>").to_owned(),
                task.function.module,
                function_span,
            )
        });
        self.runtime.module = previous_module;
        self.runtime.current_source = previous_source;
        self.runtime.current_references = previous_references;
        if matches!(result, Ok(CoroutineState::Yielded(_))) {
            self.runtime.coroutines.insert(id, task);
            if let Err(error) = self.enforce_memory_limit() {
                self.runtime.coroutines.remove(&id);
                self.runtime.reclaim_cells();
                return Err(error);
            }
        } else {
            drop(task);
        }
        self.runtime.reclaim_cells();
        result
    }
    /// Cancel one task immediately, dropping its locals and open iterators. Mutations persist.
    pub fn cancel_coroutine(&mut self, id: CoroutineId) -> bool {
        let removed = self.runtime.coroutines.remove(&id).is_some();
        self.runtime.reclaim_cells();
        removed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tasks_and_nested_frames_share_program_statement_storage() {
        let program = Program::compile("fn work() { while true { if true { yield 1 } } }").unwrap();
        let cancellation = CancellationToken::default();
        let limits = ExecutionLimits::new(1000);
        let mut script = program
            .instantiate(limits, &cancellation, &[], &[], &[], &[])
            .unwrap();
        let StmtKind::Function { body, .. } = &program.parsed.module.items[0].kind else {
            panic!()
        };
        let StmtKind::While {
            body: loop_body, ..
        } = &body.stmts[0].kind
        else {
            panic!()
        };
        let StmtKind::If { then_block, .. } = &loop_body.stmts[0].kind else {
            panic!()
        };
        for _ in 0..16 {
            let id = script.spawn_coroutine("work", &[], limits).unwrap();
            let Frame::Block { statements, .. } = &script.runtime.coroutines[&id].frames[0] else {
                panic!()
            };
            assert!(Rc::ptr_eq(statements, &body.stmts));
            for _ in 0..2 {
                script.resume_coroutine(id, limits).unwrap();
                let frames = &script.runtime.coroutines[&id].frames;
                let Frame::Block { statements, .. } = frames.last().unwrap() else {
                    panic!()
                };
                assert!(Rc::ptr_eq(statements, &then_block.stmts));
                let Frame::While { body, .. } = &frames[1] else {
                    panic!()
                };
                assert!(Rc::ptr_eq(body, &loop_body.stmts));
            }
        }
    }
}
