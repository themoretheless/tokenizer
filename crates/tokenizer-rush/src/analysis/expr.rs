use super::shape::{disjoint, lvalue_root};
use super::{Checker, MemberCompletion, NameReference, Shape};
use crate::{Builtin, Expr, ExprKind, InterpolationPart, RecordUpdateEntry, ValueType};
use std::collections::HashMap;
use themoretheless_tokenizer_core::Span;

#[derive(Clone)]
pub(super) enum PipeArg {
    None,
    Prepend(Span, Shape),
    Placeholder(Shape),
}

impl<'s> Checker<'s> {
    pub(super) fn check_index(&mut self, object: &Expr<'s>, index: &Expr<'s>) {
        if let Some(fields) = self.known_record_fields(object) {
            if self.shape(index).rejects(&ValueType::String) {
                self.error(index.span, "index-type", "Record index must be a string");
            } else if let Some(key) = Self::literal_string(index)
                && !fields.contains(&key)
            {
                self.error(
                    index.span,
                    "unknown-record-field",
                    "Unknown field in record",
                );
            }
            return;
        }
        let length = match self.shape(object) {
            Shape::Typed(ValueType::Vector(size)) => Some(size),
            Shape::Tuple(items) | Shape::List(items) => Some(items.len()),
            Shape::Typed(ValueType::Tuple(items)) => Some(items.len()),
            Shape::Typed(ValueType::List(_)) => None,
            Shape::Typed(_) => {
                self.error(
                    object.span,
                    "index-object",
                    "Value does not support indexing",
                );
                return;
            }
            _ => return,
        };
        if self.shape(index).rejects(&ValueType::Number) {
            self.error(
                index.span,
                "index-type",
                "Collection index must be an integer",
            );
        } else if let Some(number) = Self::literal_number(index)
            && (!number.is_finite()
                || number < 0.0
                || number.fract() != 0.0
                || number >= usize::MAX as f64
                || length.is_some_and(|size| number >= size as f64))
        {
            self.error(
                index.span,
                "index-bounds",
                "Invalid or out-of-bounds collection index",
            );
        }
    }

    pub(super) fn check_math_arguments(&mut self, builtin: Builtin, supplied: &[(Span, Shape)]) {
        let signature: &[ValueType] = match builtin {
            Builtin::Translation | Builtin::Scaling => &[ValueType::Vector(3)],
            Builtin::TransformPoint | Builtin::TransformDirection => {
                &[ValueType::Matrix4, ValueType::Vector(3)]
            }
            Builtin::RotationMatrix => &[ValueType::Quaternion],
            Builtin::Slerp => &[
                ValueType::Quaternion,
                ValueType::Quaternion,
                ValueType::Number,
            ],
            Builtin::Transform => &[ValueType::Mesh, ValueType::Matrix4],
            Builtin::Translate => &[ValueType::Polygon, ValueType::Vector(2)],
            Builtin::Rotate => &[ValueType::Polygon],
            Builtin::AxisAngle => &[ValueType::Vector(3)],
            Builtin::Degrees | Builtin::Radians => &[ValueType::Number],
            _ => &[],
        };
        for ((span, shape), expected) in supplied.iter().zip(signature) {
            if shape.rejects(expected) {
                self.error(
                    *span,
                    "argument-type",
                    "Transformation argument does not match operation",
                );
            }
        }
        let angle_position = match builtin {
            Builtin::RotationX | Builtin::RotationY | Builtin::RotationZ => Some(0),
            Builtin::AxisAngle | Builtin::Rotate => Some(1),
            _ => None,
        };
        if let Some((span, shape)) = angle_position.and_then(|index| supplied.get(index))
            && shape.rejects(&ValueType::Number)
            && shape.rejects(&ValueType::Angle)
        {
            self.error(
                *span,
                "argument-type",
                "Rotation angle must be a number or angle",
            );
        }
        let vector_count = match builtin {
            Builtin::Normalize | Builtin::Length => 1,
            Builtin::Cross | Builtin::Dot => 2,
            _ => 0,
        };
        for (span, shape) in supplied.iter().take(vector_count) {
            let rejected = if builtin == Builtin::Cross {
                shape.rejects(&ValueType::Vector(3))
            } else {
                !matches!(shape, Shape::Unknown | Shape::Typed(ValueType::Vector(_)))
            };
            if rejected {
                self.error(
                    *span,
                    "argument-type",
                    "Mathematical argument requires a compatible vector",
                );
            }
        }
        if builtin == Builtin::Lerp {
            for (span, shape) in supplied.iter().take(2) {
                if !matches!(
                    shape,
                    Shape::Unknown
                        | Shape::Typed(ValueType::Number | ValueType::Int | ValueType::Vector(_))
                ) {
                    self.error(*span, "argument-type", "lerp requires numbers or vectors");
                }
            }
            if let Some((span, shape)) = supplied.get(2)
                && shape.rejects(&ValueType::Number)
            {
                self.error(*span, "argument-type", "lerp factor must be a number");
            }
        }
        if matches!(builtin, Builtin::Dot | Builtin::Lerp)
            && let [(_, left), (span, right), ..] = supplied
        {
            match (left, right) {
                (Shape::Typed(ValueType::Vector(a)), Shape::Typed(ValueType::Vector(b)))
                    if a != b =>
                {
                    self.error(*span, "vector-dimensions", "Vector dimensions must match");
                }
                (
                    Shape::Typed(ValueType::Vector(_)),
                    Shape::Typed(ValueType::Number | ValueType::Int),
                )
                | (
                    Shape::Typed(ValueType::Number | ValueType::Int),
                    Shape::Typed(ValueType::Vector(_)),
                ) if builtin == Builtin::Lerp => {
                    self.error(
                        *span,
                        "argument-type",
                        "lerp endpoints must have matching types",
                    );
                }
                _ => (),
            }
        }
    }

    pub(super) fn call(
        &mut self,
        callee: &Expr<'s>,
        arguments: &[Expr<'s>],
        pipe: PipeArg,
    ) -> Shape {
        let is_prepend = matches!(pipe, PipeArg::Prepend(..));
        let is_placeholder_pipe = matches!(pipe, PipeArg::Placeholder(_));
        // arena_run executes its callback inside an arena scope: analyze the
        // callback body as if it were a region body, so escapes lint as
        // region-escape (hard errors when the descriptor is a statically
        // known strict arena(...) literal).
        let arena_callback = if matches!(self.known_builtin(callee), Some(Builtin::ArenaRun)) {
            1usize.checked_sub(usize::from(is_prepend))
        } else {
            None
        };
        for (position, argument) in arguments.iter().enumerate() {
            if is_placeholder_pipe && crate::catalog::is_pipeline_placeholder(argument) {
                continue;
            }
            if Some(position) == arena_callback {
                let strict = position
                    .checked_sub(1)
                    .and_then(|index| arguments.get(index))
                    .is_some_and(|descriptor| self.is_strict_arena_expr(descriptor));
                self.region_depth += 1;
                self.region_strict.push(strict);
                self.expr(argument);
                self.region_strict.pop();
                self.region_depth -= 1;
            } else {
                self.expr(argument);
            }
        }
        // A named callback whose body is known to leak cells out of its
        // implicit call region will leak them out of the arena run too.
        if let Some(position) = arena_callback
            && let Some(callback) = arguments.get(position)
            && !(is_placeholder_pipe && crate::catalog::is_pipeline_placeholder(callback))
            && let ExprKind::Name(name) = &callback.kind
        {
            let leaks = self
                .scopes
                .iter()
                .rev()
                .find_map(|scope| scope.get(name.text))
                .is_some_and(|binding| self.cell_leaking_functions.contains(&binding.1.start));
            if leaks {
                let strict = position
                    .checked_sub(1)
                    .and_then(|index| arguments.get(index))
                    .is_some_and(|descriptor| self.is_strict_arena_expr(descriptor));
                let message = "Callback may leak captured cells out of the arena run; drop or move() them before the run ends";
                if strict {
                    self.error(callback.span, "arena-escape", message);
                } else {
                    self.warn(callback.span, "arena-escape", message);
                }
            }
        }
        if self.calls && self.known_suspending(callee) {
            self.error(
                callee.span,
                "coroutine-call",
                "Suspending functions require spawn_coroutine instead of a synchronous call",
            );
        }
        let supplied: Vec<(Span, Shape)> = match &pipe {
            PipeArg::None => arguments
                .iter()
                .map(|arg| (arg.span, self.shape(arg)))
                .collect(),
            PipeArg::Prepend(span, shape) => std::iter::once((*span, shape.clone()))
                .chain(arguments.iter().map(|arg| (arg.span, self.shape(arg))))
                .collect(),
            PipeArg::Placeholder(piped_shape) => arguments
                .iter()
                .map(|arg| {
                    if crate::catalog::is_pipeline_placeholder(arg) {
                        (arg.span, piped_shape.clone())
                    } else {
                        (arg.span, self.shape(arg))
                    }
                })
                .collect(),
        };
        if self.calls
            && let Some(builtin) = self.known_builtin(callee)
        {
            self.check_math_arguments(builtin, &supplied);
        }
        let result_shape = self.applied_result_shape(
            callee,
            &supplied
                .iter()
                .map(|(_, shape)| shape.clone())
                .collect::<Vec<_>>(),
        );
        if self.calls
            && let Some((name, None)) = self.user_constructor(callee)
        {
            if self.collect_members
                && let Some(Expr {
                    kind: ExprKind::Map(fields),
                    ..
                }) = arguments.first()
                && let Some(definition) = self.user_types.get(&name)
            {
                for (key, _) in fields {
                    if let ExprKind::Name(field) = &key.kind
                        && let Some(span) = definition.field_spans.get(field.text)
                    {
                        self.references.push(NameReference {
                            usage: field.span,
                            definition: Some(*span),
                            definition_module: definition
                                .module
                                .clone()
                                .filter(|m| self.module.as_ref() != Some(m)),
                        });
                    }
                }
            }

            if let Some((_, shape)) = supplied.first() {
                if let Shape::Record(fields) = shape {
                    let expected = self.user_types[&name].fields.clone().unwrap_or_default();
                    if fields.keys().ne(expected.keys()) {
                        self.error(
                            callee.span,
                            "struct-fields",
                            "Struct fields must exactly match declaration",
                        );
                    }
                    for (field, ty) in expected {
                        if fields.get(&field).is_some_and(|shape| shape.rejects(&ty)) {
                            self.error(
                                callee.span,
                                "struct-field-type",
                                "Struct field type does not match declaration",
                            );
                        }
                    }
                } else if matches!(shape, Shape::Typed(ValueType::User(actual)) if actual == &name)
                {
                    // Same nominal struct (for example Point({ ..p, x: 0 })) is valid.
                } else if !matches!(shape, Shape::Unknown) {
                    self.error(
                        callee.span,
                        "struct-fields",
                        "Struct constructor requires a record",
                    );
                }
            }
        }
        if self.calls && self.known_non_callable(callee) {
            self.error(
                callee.span,
                "not-callable",
                "Value cannot be called as a function",
            );
        }
        if self.calls
            && let Some(builtin) = self.known_builtin(callee)
        {
            for &(position, expected) in builtin.callback_arities() {
                if let Some(index) = position.checked_sub(usize::from(is_prepend))
                    && let Some(callback) = arguments.get(index)
                    && !(is_placeholder_pipe && crate::catalog::is_pipeline_placeholder(callback))
                {
                    if self.known_suspending(callback) {
                        self.error(
                            callback.span,
                            "coroutine-call",
                            "Synchronous callbacks cannot suspend",
                        );
                    }
                    if self.known_non_callable(callback) {
                        self.error(callback.span, "callback-type", "Callback must be callable");
                    }
                    if let Some(arities) = self.known_arity(callback)
                        && !arities.iter().any(|arity| arity.contains(&expected))
                    {
                        self.error(
                            callback.span,
                            "callback-argument-count",
                            "Callback argument count does not match operation",
                        );
                    }
                }
            }
        }
        if self.calls
            && let Some(arity) = self.known_arity(callee)
            && !arity.iter().any(|range| range.contains(&supplied.len()))
        {
            self.error(
                callee.span,
                "argument-count",
                "Argument count does not match function signature",
            );
        }
        let user_parameters = self.known_user_parameters(callee);
        if self.calls
            && let Some(parameters) = user_parameters
        {
            for ((span, shape), expected) in supplied.iter().zip(parameters) {
                if let Some(expected) = expected
                    && shape.rejects(&expected)
                {
                    self.error(
                        *span,
                        "argument-type",
                        "Argument type does not match function annotation",
                    );
                }
            }
        }
        let host = self.known_host(callee);
        if self.calls
            && let Some(host) = &host
        {
            if !host.transactional && !self.try_blocks.is_empty() {
                self.error(
                    callee.span,
                    "non-transactional-host",
                    "Contextual host function has external side effects that cannot be rolled back by try",
                );
            }
            for ((span, shape), expected) in supplied.iter().zip(&host.parameters) {
                if shape.rejects(expected) {
                    self.error(
                        *span,
                        "argument-type",
                        "Argument type does not match registered host signature",
                    );
                }
            }
        }
        self.expr(callee);
        result_shape
    }

    pub(super) fn condition(&mut self, expression: &Expr<'s>) {
        if self.calls && self.shape(expression).rejects(&ValueType::Bool) {
            self.error(
                expression.span,
                "condition-type",
                "Condition must be a boolean",
            );
        }
        self.expr(expression);
    }

    pub(super) fn expr(&mut self, expr: &Expr<'s>) {
        match &expr.kind {
            // Stage A: the operand is analysed; result hints arrive in stage B.
            ExprKind::Await(value) => self.expr(value),
            ExprKind::Try(value) => {
                if self.calls {
                    let operand = self.shape(value);
                    if !self.try_blocks.is_empty() {
                        match self.try_family(value) {
                            Ok(_) => {}
                            Err(()) => self.error(
                                expr.span,
                                "try-type",
                                "? requires an Option or Result value",
                            ),
                        }
                        let family_shape = match (&operand, self.try_family(value)) {
                            (Shape::Typed(ValueType::Option(_) | ValueType::Result(_, _)), _) => {
                                operand
                            }
                            (_, Ok(Some(true))) => {
                                Shape::Typed(ValueType::Option(Box::new(ValueType::Null)))
                            }
                            (_, Ok(Some(false))) => Shape::Typed(ValueType::Result(
                                Box::new(ValueType::Null),
                                Box::new(ValueType::Null),
                            )),
                            _ => operand,
                        };
                        self.try_blocks
                            .last_mut()
                            .unwrap()
                            .push((expr.span, family_shape));
                    } else {
                        let result = self.return_types.last().cloned().flatten();
                        match (&operand, result.as_ref()) {
                            (Shape::Typed(ValueType::Option(_)), Some(ValueType::Option(_))) => {}
                            (
                                Shape::Typed(ValueType::Result(_, error)),
                                Some(ValueType::Result(_, expected)),
                            ) if !disjoint(error, expected) => {}
                            (
                                Shape::Unknown,
                                Some(ValueType::Option(_) | ValueType::Result(_, _)),
                            ) => {}
                            (
                                Shape::Unknown
                                | Shape::Typed(
                                    ValueType::Option(_) | ValueType::Result(_, _),
                                ),
                                None,
                            ) => {}
                            _ => self.error(
                                expr.span,
                                "try-type",
                                "? requires Option or Result compatible with the enclosing function return type",
                            ),
                        }
                    }
                } else if let Some(current) = self.try_blocks.last_mut() {
                    current.push((expr.span, Shape::Unknown));
                }
                self.expr(value);
            }
            ExprKind::TryBlock(body) => {
                let before_moved = self.moved.clone();
                self.try_blocks.push(Vec::new());
                self.region_depth += 1;
                self.region_strict.push(false);
                self.block(body);
                self.region_strict.pop();
                self.region_depth -= 1;
                let propagated = self.try_blocks.pop().unwrap_or_default();
                let tail_expr = match body.stmts.last().map(|stmt| &stmt.kind) {
                    Some(crate::StmtKind::Expr(last) | crate::StmtKind::Show(last)) => Some(last),
                    _ => None,
                };
                let guaranteed_commit = propagated.is_empty()
                    && tail_expr.is_some_and(|last| {
                        matches!(
                            &last.kind,
                            ExprKind::Call { callee, arguments }
                                if arguments.len() == 1
                                    && matches!(
                                        self.known_builtin(callee),
                                        Some(Builtin::Some | Builtin::Ok)
                                    )
                        )
                    });
                if !guaranteed_commit {
                    self.moved = before_moved;
                }
                let tail_shape =
                    tail_expr.map_or(Shape::Typed(ValueType::Null), |last| self.shape(last));
                let tail_family = tail_expr.map_or(Err(()), |last| self.try_family(last));
                if self.calls {
                    if tail_family.is_err() {
                        self.error(
                            expr.span,
                            "try-type",
                            "try block must evaluate to an Option or Result value",
                        );
                    }
                    let mut expected_family: Option<ValueType> = match (&tail_shape, tail_family) {
                        (
                            Shape::Typed(ty @ (ValueType::Option(_) | ValueType::Result(_, _))),
                            _,
                        ) => Some(ty.clone()),
                        (_, Ok(Some(true))) => Some(ValueType::Option(Box::new(ValueType::Null))),
                        (_, Ok(Some(false))) => Some(ValueType::Result(
                            Box::new(ValueType::Null),
                            Box::new(ValueType::Null),
                        )),
                        _ => None,
                    };
                    for (span, op_shape) in &propagated {
                        match (&op_shape, &expected_family) {
                            (Shape::Typed(ValueType::Option(_)), Some(ValueType::Option(_))) => {}
                            (
                                Shape::Typed(ValueType::Result(_, err_a)),
                                Some(ValueType::Result(_, err_b)),
                            ) if *err_a == Box::new(ValueType::Null)
                                || *err_b == Box::new(ValueType::Null)
                                || !disjoint(err_a, err_b) => {}
                            (
                                Shape::Typed(ty @ (ValueType::Option(_) | ValueType::Result(_, _))),
                                None,
                            ) => {
                                expected_family = Some(ty.clone());
                            }
                            (Shape::Unknown, _) => {}
                            (
                                Shape::Typed(ValueType::Option(_) | ValueType::Result(_, _)),
                                Some(_),
                            ) => {
                                self.error(
                                    *span,
                                    "try-type",
                                    "? inside try block must match the block's Option or Result type",
                                );
                            }
                            _ => {}
                        }
                    }
                }
                self.expression_shapes
                    .insert((expr.span.start, expr.span.end), tail_shape);
            }
            ExprKind::Region {
                strict,
                budget,
                body,
                ..
            } => {
                if let Some(budget) = budget {
                    self.expr(budget);
                    if self.calls && self.shape(budget).rejects(&ValueType::Number) {
                        self.error(
                            budget.span,
                            "region-budget",
                            "Region budget must be a number",
                        );
                    }
                }
                let outer_level = self.region_depth;
                self.region_depth += 1;
                self.region_strict.push(*strict);
                self.scopes.push(HashMap::new());
                self.scope_spans.push(body.span);
                self.statements(&body.stmts);
                let tail_expr = match body.stmts.last().map(|stmt| &stmt.kind) {
                    Some(
                        crate::StmtKind::Expr(last)
                        | crate::StmtKind::Show(last)
                        | crate::StmtKind::Declaration { value: last, .. }
                        | crate::StmtKind::Destructure { value: last, .. }
                        | crate::StmtKind::LetElse { value: last, .. },
                    ) => Some(last),
                    _ => None,
                };
                let tail_shape = match body.stmts.last().map(|stmt| &stmt.kind) {
                    Some(
                        crate::StmtKind::Expr(last)
                        | crate::StmtKind::Show(last)
                        | crate::StmtKind::Declaration { value: last, .. }
                        | crate::StmtKind::Destructure { value: last, .. }
                        | crate::StmtKind::LetElse { value: last, .. },
                    ) => self.shape(last),
                    Some(crate::StmtKind::If { .. } | crate::StmtKind::IfLet { .. }) => {
                        Shape::Unknown
                    }
                    _ => Shape::Typed(ValueType::Null),
                };
                if let Some(tail) = tail_expr
                    && !self.is_promote_call(tail)
                    && !self.is_move_call(tail)
                {
                    self.check_escape(
                        tail,
                        outer_level,
                        "Region expression result may capture cells allocated inside the region; they will be promoted to an outer region",
                    );
                }
                self.scopes.pop();
                self.scope_spans.pop();
                self.region_strict.pop();
                self.region_depth -= 1;
                self.expression_shapes
                    .insert((expr.span.start, expr.span.end), tail_shape);
            }
            ExprKind::If {
                condition,
                then_value,
                else_value,
            } => {
                self.condition(condition);
                let before = self.moved.clone();
                self.expr(then_value);
                let then_moved = std::mem::replace(&mut self.moved, before);
                self.expr(else_value);
                self.moved.extend(then_moved);
            }
            ExprKind::IfLet {
                pattern,
                value,
                then_value,
                else_value,
            } => {
                self.expr(value);
                let shape = self.shape(value);
                let before = self.moved.clone();
                self.scopes.push(HashMap::new());
                self.scope_spans.push(then_value.span);
                self.match_bindings(pattern, then_value.span.start);
                self.match_pattern_types(pattern, &shape);
                self.expr(then_value);
                let left = self.shape(then_value);
                self.scopes.pop();
                self.scope_spans.pop();
                let then_moved = std::mem::replace(&mut self.moved, before);
                self.expr(else_value);
                let right = self.shape(else_value);
                self.moved.extend(then_moved);
                let result = if left == right {
                    left
                } else {
                    Shape::Alternatives(vec![left, right])
                };
                self.expression_shapes
                    .insert((expr.span.start, expr.span.end), result);
            }
            ExprKind::Lambda {
                parameters, body, ..
            } => {
                self.return_types.push(None);
                self.inferred_returns.push(Vec::new());
                let saved_try = std::mem::take(&mut self.try_blocks);
                let saved_moved = std::mem::take(&mut self.moved);
                let saved_loops = std::mem::take(&mut self.loop_moved);
                self.scopes.push(HashMap::new());
                self.scope_spans.push(body.span);
                for parameter in parameters {
                    self.pattern(parameter, body.span.start);
                }
                self.expr(body);
                self.loop_moved = saved_loops;
                self.moved = saved_moved;
                self.try_blocks = saved_try;
                self.return_types.pop();
                self.inferred_returns.pop();
                self.scopes.pop();
                self.scope_spans.pop();
            }
            ExprKind::Assign {
                operator,
                target,
                value,
            } => {
                if self.calls
                    && *operator == "="
                    && let ExprKind::Name(name) = &target.kind
                    && let Some(expected) = self
                        .scopes
                        .iter()
                        .rev()
                        .find_map(|scope| scope.get(name.text))
                        .and_then(|binding| self.binding_types.get(&binding.1.start))
                    && self.shape(value).rejects(expected)
                {
                    self.error(
                        value.span,
                        "assignment-type",
                        "Assigned value type does not match binding type",
                    );
                }
                // Member/index/swizzle mutation is allowed only through a
                // mutable root binding, matching the runtime and spec §3.
                if let Some(root) = lvalue_root(target)
                    && self
                        .scopes
                        .iter()
                        .rev()
                        .find_map(|scope| scope.get(root.text))
                        .map(|binding| binding.0)
                        == Some(true)
                {
                    self.error(
                        root.span,
                        "immutable-binding",
                        "Cannot assign through an immutable binding",
                    );
                }
                if self.calls
                    && let ExprKind::Member { object, field } = &target.kind
                {
                    let nested_on_vector = match &object.kind {
                        ExprKind::Member { object: inner, .. }
                        | ExprKind::Index { object: inner, .. } => {
                            matches!(self.shape(inner), Shape::Typed(ValueType::Vector(_)))
                        }
                        _ => false,
                    };
                    if nested_on_vector {
                        self.error(
                            field.span,
                            "vector-component",
                            "Vector components do not support nested access",
                        );
                    } else if let Shape::Typed(ValueType::Vector(size)) = self.shape(object)
                        && let Some(swizzle) = crate::catalog::parse_vector_swizzle(field.text)
                        && swizzle.max_index() < size
                    {
                        if swizzle.has_duplicates() {
                            self.error(
                                field.span,
                                "swizzle-assignment",
                                "Vector swizzle assignment cannot repeat components",
                            );
                        } else if *operator == "=" {
                            let expected = if swizzle.len == 1 {
                                ValueType::Number
                            } else {
                                ValueType::Vector(swizzle.len as usize)
                            };
                            if self.shape(value).rejects(&expected) {
                                self.error(
                                    value.span,
                                    "assignment-type",
                                    "Assigned value type does not match vector swizzle",
                                );
                            }
                        }
                    }
                }
                if *operator != "=" {
                    let operation = match *operator {
                        "+=" => "+",
                        "-=" => "-",
                        "*=" => "*",
                        "/=" => "/",
                        "%=" => "%",
                        "<<=" => "<<",
                        ">>=" => ">>",
                        "&=" => "&",
                        "^=" => "^",
                        _ => "",
                    };
                    let binary = Expr {
                        span: expr.span,
                        kind: ExprKind::Binary {
                            operator: operation,
                            left: target.clone(),
                            right: value.clone(),
                        },
                    };
                    if self.calls
                        && let ExprKind::Name(name) = &target.kind
                        && let Some(expected) = self
                            .scopes
                            .iter()
                            .rev()
                            .find_map(|scope| scope.get(name.text))
                            .and_then(|binding| self.binding_types.get(&binding.1.start))
                        && self.shape(&binary).rejects(expected)
                    {
                        self.error(
                            expr.span,
                            "assignment-type",
                            "Compound assignment changes binding type",
                        );
                    }
                    if self.calls
                        && let ExprKind::Member { object, field } = &target.kind
                        && let Shape::Typed(ValueType::Vector(size)) = self.shape(object)
                        && let Some(swizzle) = crate::catalog::parse_vector_swizzle(field.text)
                        && swizzle.max_index() < size
                        && !swizzle.has_duplicates()
                    {
                        let expected = if swizzle.len == 1 {
                            ValueType::Number
                        } else {
                            ValueType::Vector(swizzle.len as usize)
                        };
                        if self.shape(&binary).rejects(&expected) {
                            self.error(
                                expr.span,
                                "assignment-type",
                                "Compound assignment changes vector swizzle type",
                            );
                        }
                    }
                    self.expr(&binary);
                } else {
                    self.expr(value);
                    // Plain reassignment to a binding name revives a moved cell;
                    // member/index writes read the root binding and must not revive it.
                    if let ExprKind::Name(name) = &target.kind {
                        let id = self
                            .scopes
                            .iter()
                            .rev()
                            .find_map(|scope| scope.get(name.text))
                            .map(|binding| binding.1.start);
                        if let Some(id) = id {
                            self.moved.remove(&id);
                        }
                    }
                    self.expr(target);
                }
                // Compound assignment writes a freshly computed value into an
                // existing outer cell; no region data or cell can flow out.
                if self.region_depth > 0
                    && *operator == "="
                    && let Some(name) = lvalue_root(target)
                    && let Some(binding) = self
                        .scopes
                        .iter()
                        .rev()
                        .find_map(|scope| scope.get(name.text))
                {
                    let target_level = self
                        .binding_regions
                        .get(&binding.1.start)
                        .copied()
                        .unwrap_or(0);
                    if self.region_depth > target_level
                        && !self.is_promote_call(value)
                        && !self.is_move_call(value)
                    {
                        self.check_escape(
                            value,
                            target_level,
                            "Assigned value may capture cells allocated in an inner region; they will be promoted to the target binding's region",
                        );
                    }
                }
            }
            ExprKind::Unary {
                operator: "not" | "!",
                value,
            } => self.condition(value),
            ExprKind::Unary {
                operator: "~",
                value,
            } => {
                let shape = self.shape(value);
                if self.calls && shape.rejects(&ValueType::Int) {
                    self.error(
                        value.span,
                        "unary-operand",
                        "Bitwise not requires an integer",
                    );
                }
                self.expr(value);
            }
            ExprKind::Unary {
                operator: "+" | "-",
                value,
            } => {
                let shape = self.shape(value);
                if self.calls
                    && [
                        ValueType::Number,
                        ValueType::Int,
                        ValueType::Vector(2),
                        ValueType::Vector(3),
                        ValueType::Vector(4),
                    ]
                    .iter()
                    .all(|ty| shape.rejects(ty))
                {
                    self.error(
                        value.span,
                        "unary-operand",
                        "Unary sign requires a number or vector",
                    );
                }
                self.expr(value);
            }
            ExprKind::Unary { value, .. } => self.expr(value),
            ExprKind::Binary {
                left,
                right,
                operator: "??",
            } => {
                if self.calls {
                    match self.try_family(left) {
                        Ok(Some(true)) => {
                            let fallback = self.shape(right);
                            if let Shape::Typed(ValueType::Option(inner)) = self.shape(left)
                                && fallback.rejects(&inner)
                            {
                                self.error(
                                    right.span,
                                    "coalesce-fallback-type",
                                    "?? fallback must match the Option payload type",
                                );
                            } else if let Some(payload) = self.some_payload(left)
                                && coalesce_container_conflict(&self.shape(payload), &fallback)
                            {
                                // `Some([1])` has no concrete `Option[T]` type,
                                // so the typed path above cannot see it; the
                                // container kind is the provable part.
                                self.error(
                                    right.span,
                                    "coalesce-fallback-type",
                                    "?? fallback must match the Option payload type",
                                );
                            }
                        }
                        Ok(None) => {}
                        _ => self.error(
                            left.span,
                            "coalesce-option-type",
                            "?? requires an Option on the left",
                        ),
                    }
                }
                self.expr(left);
                self.expr(right);
            }
            ExprKind::Binary {
                left,
                right,
                operator: "and" | "or" | "&&" | "||",
            } => {
                self.condition(left);
                self.condition(right);
            }
            ExprKind::Binary {
                left,
                right,
                operator,
            } => {
                if self.calls && matches!(*operator, "<" | ">" | "<=" | ">=") {
                    for operand in [left, right] {
                        if self.shape(operand).rejects(&ValueType::Number) {
                            self.error(
                                operand.span,
                                "comparison-operand",
                                "Ordered comparison requires a number",
                            );
                        }
                    }
                }
                if self.calls && matches!(*operator, "&" | "^" | "<<" | ">>") {
                    for operand in [left, right] {
                        if self.shape(operand).rejects(&ValueType::Int) {
                            self.error(
                                operand.span,
                                "bitwise-operand",
                                "Bitwise operation requires integers",
                            );
                        }
                    }
                }
                if self.calls && matches!(*operator, "+" | "-" | "*" | "/" | "%" | "**") {
                    let a = self.shape(left);
                    let b = self.shape(right);
                    let specialized = |shape: &Shape| {
                        matches!(
                            shape,
                            Shape::Typed(
                                ValueType::Vector(_)
                                    | ValueType::Matrix4
                                    | ValueType::Quaternion
                                    | ValueType::Angle
                            )
                        )
                    };
                    if !specialized(&a) && !specialized(&b) {
                        let is_list = |shape: &Shape| {
                            matches!(shape, Shape::List(_) | Shape::Typed(ValueType::List(_)))
                        };
                        // A binding the checker cannot shape yet (for example
                        // `mut rows = []` grown through `rows += [[i, j]]`) may
                        // still hold the list the runtime concatenates, so the
                        // unknown side of `+` is not a rejection.
                        let maybe_list =
                            |shape: &Shape| is_list(shape) || matches!(shape, Shape::Unknown);
                        let valid = !a.rejects(&ValueType::Number)
                            && !b.rejects(&ValueType::Number)
                            || (*operator == "+"
                                && !a.rejects(&ValueType::String)
                                && !b.rejects(&ValueType::String))
                            || (*operator == "+" && maybe_list(&a) && maybe_list(&b));
                        if !valid {
                            self.error(
                                expr.span,
                                "arithmetic-operands",
                                "Arithmetic requires numbers or compatible operands",
                            );
                        }
                    }
                    if let (Shape::Typed(a), Shape::Typed(b)) = (&a, &b)
                        && (matches!(a, ValueType::Vector(_)) || matches!(b, ValueType::Vector(_)))
                    {
                        let valid = match (a, b, *operator) {
                            (ValueType::Vector(a), ValueType::Vector(b), "+" | "-") => a == b,
                            (
                                ValueType::Vector(_),
                                ValueType::Number | ValueType::Int,
                                "*" | "/",
                            )
                            | (ValueType::Number | ValueType::Int, ValueType::Vector(_), "*") => {
                                true
                            }
                            _ => false,
                        };
                        if !valid {
                            self.error(
                                expr.span,
                                "vector-operands",
                                "Invalid vector operands or dimensions",
                            );
                        }
                    }
                    if let (Shape::Typed(a), Shape::Typed(b)) = (&a, &b)
                        && (matches!(
                            a,
                            ValueType::Matrix4 | ValueType::Quaternion | ValueType::Angle
                        ) || matches!(
                            b,
                            ValueType::Matrix4 | ValueType::Quaternion | ValueType::Angle
                        ))
                        && !matches!(a, ValueType::Vector(_))
                        && !matches!(b, ValueType::Vector(_))
                    {
                        let valid = matches!(
                            (a, b, *operator),
                            (ValueType::Matrix4, ValueType::Matrix4, "*")
                                | (ValueType::Quaternion, ValueType::Quaternion, "*")
                                | (ValueType::Angle, ValueType::Angle, "+" | "-")
                                | (
                                    ValueType::Angle,
                                    ValueType::Number | ValueType::Int,
                                    "*" | "/"
                                )
                                | (ValueType::Number | ValueType::Int, ValueType::Angle, "*")
                        );
                        if !valid {
                            self.error(
                                expr.span,
                                "math-operands",
                                "Invalid matrix, quaternion or angle operands",
                            );
                        }
                    }
                }
                self.expr(left);
                self.expr(right);
            }
            ExprKind::Call { callee, arguments } => {
                if matches!(&callee.kind, ExprKind::Name(name) if name.text == "move")
                    && !self.scopes.iter().any(|scope| scope.contains_key("move"))
                {
                    self.move_call(expr.span, arguments);
                } else {
                    self.call(callee, arguments, PipeArg::None);
                }
            }
            ExprKind::Member { object, field } => {
                self.member_reference(object, field);
                let check_member = self.calls && !field.text.is_empty();
                if check_member {
                    let unsupported = match self.shape(object) {
                        Shape::Typed(ty) => !matches!(
                            ty,
                            ValueType::Vector(_) | ValueType::Mesh | ValueType::User(_)
                        ),
                        Shape::List(_) | Shape::Tuple(_) => true,
                        _ => false,
                    };
                    if unsupported {
                        self.error(
                            field.span,
                            "member-object",
                            "Value does not support member access",
                        );
                    }
                }
                if self.collect_members {
                    let object_shape = self.shape(object);
                    let members = if let Some(fields) = self.struct_fields(&object_shape) {
                        fields.into_keys().collect()
                    } else {
                        match object_shape {
                            Shape::Record(fields) => fields.into_keys().collect(),
                            Shape::Typed(ValueType::Vector(size)) => ["x", "y", "z", "w"]
                                .iter()
                                .take(size)
                                .map(|name| (*name).to_owned())
                                .collect(),
                            Shape::Typed(ValueType::Mesh) => {
                                vec!["triangles".into(), "vertices".into()]
                            }
                            _ => Vec::new(),
                        }
                    };
                    self.member_completions.push(MemberCompletion {
                        name_span: field.span,
                        members,
                    });
                }
                if check_member
                    && matches!(self.shape(object), Shape::Typed(ValueType::Mesh))
                    && !matches!(field.text, "vertices" | "triangles")
                {
                    self.error(field.span, "mesh-field", "Unknown mesh field");
                }
                if check_member
                    && let Some(fields) = self.known_record_fields(object)
                    && !fields.iter().any(|name| name == field.text)
                {
                    self.error(
                        field.span,
                        "unknown-record-field",
                        "Unknown field in record",
                    );
                }
                if check_member && let Shape::Typed(ValueType::Vector(size)) = self.shape(object) {
                    let valid = crate::catalog::parse_vector_swizzle(field.text)
                        .is_some_and(|swizzle| swizzle.max_index() < size);
                    if !valid {
                        self.error(
                            field.span,
                            "vector-component",
                            "Unknown or out-of-bounds vector component",
                        );
                    }
                }
                self.expr(object);
            }
            ExprKind::Index { object, index } => {
                if self.calls {
                    self.check_index(object, index);
                }
                self.expr(object);
                self.expr(index);
            }
            ExprKind::List(values) | ExprKind::Tuple(values) => {
                for value in values {
                    self.expr(value);
                }
            }
            ExprKind::Map(entries) => {
                for (key, value) in entries {
                    if !matches!(key.kind, ExprKind::Name(_)) {
                        self.expr(key);
                    }
                    self.expr(value);
                }
            }
            ExprKind::RecordUpdate { entries } => {
                let target_struct = entries.first().and_then(|entry| {
                    let RecordUpdateEntry::Spread(first) = entry else {
                        return None;
                    };
                    if let Shape::Typed(ValueType::User(id)) = self.shape(first)
                        && self
                            .user_types
                            .get(&id)
                            .and_then(|d| d.fields.as_ref())
                            .is_some()
                    {
                        Some(id)
                    } else {
                        None
                    }
                });
                for entry in entries {
                    match entry {
                        RecordUpdateEntry::Spread(spread) => {
                            self.expr(spread);
                            if self.calls {
                                let shape = self.shape(spread);
                                let is_struct = matches!(
                                    &shape,
                                    Shape::Typed(ValueType::User(id))
                                        if self.user_types.get(id).and_then(|d| d.fields.as_ref()).is_some()
                                );
                                match (&target_struct, &shape) {
                                    (_, Shape::Unknown) => {}
                                    (Some(expected_id), Shape::Typed(ValueType::User(actual)))
                                        if is_struct =>
                                    {
                                        if expected_id != actual {
                                            self.error(
                                                spread.span,
                                                "spread-type",
                                                "Cannot spread a different struct type into struct update",
                                            );
                                        }
                                    }
                                    (Some(expected_id), Shape::Record(rec_fields)) => {
                                        if let Some(expected_fields) = self
                                            .user_types
                                            .get(expected_id)
                                            .and_then(|d| d.fields.clone())
                                        {
                                            for (k, v_shape) in rec_fields {
                                                if let Some(expected_ty) = expected_fields.get(k) {
                                                    if v_shape.rejects(expected_ty) {
                                                        self.error(
                                                            spread.span,
                                                            "struct-field-type",
                                                            "Struct field type does not match declaration",
                                                        );
                                                    }
                                                } else {
                                                    self.error(
                                                        spread.span,
                                                        "unknown-record-field",
                                                        "Unknown field in struct update",
                                                    );
                                                }
                                            }
                                        }
                                    }
                                    (None, Shape::Record(_)) => {}
                                    (None, _) if is_struct => {
                                        self.error(
                                            spread.span,
                                            "spread-type",
                                            "Nominal struct spread must be the base of a struct update",
                                        );
                                    }
                                    _ => {
                                        self.error(
                                            spread.span,
                                            "spread-type",
                                            "Spread operand in record update must be a record or struct",
                                        );
                                    }
                                }
                            }
                        }
                        RecordUpdateEntry::Field(key, value) => {
                            if !matches!(key.kind, ExprKind::Name(_)) {
                                self.expr(key);
                            }
                            self.expr(value);
                            if let Some(ref struct_id) = target_struct
                                && let Some(definition) = self.user_types.get(struct_id).cloned()
                            {
                                if let ExprKind::Name(field_name) = &key.kind {
                                    if self.collect_members
                                        && let Some(span) =
                                            definition.field_spans.get(field_name.text)
                                    {
                                        self.references.push(NameReference {
                                            usage: field_name.span,
                                            definition: Some(*span),
                                            definition_module: definition
                                                .module
                                                .clone()
                                                .filter(|m| self.module.as_ref() != Some(m)),
                                        });
                                    }
                                    if self.calls
                                        && let Some(ref fields) = definition.fields
                                    {
                                        if let Some(expected_ty) = fields.get(field_name.text) {
                                            if self.shape(value).rejects(expected_ty) {
                                                self.error(
                                                    value.span,
                                                    "struct-field-type",
                                                    "Struct field type does not match declaration",
                                                );
                                            }
                                        } else {
                                            self.error(
                                                field_name.span,
                                                "unknown-record-field",
                                                "Unknown field in struct update",
                                            );
                                        }
                                    }
                                } else if self.calls {
                                    self.error(
                                        key.span,
                                        "struct-fields",
                                        "Struct update field key must be an identifier",
                                    );
                                }
                            }
                        }
                    }
                }
            }
            ExprKind::Pipeline { input, stages } => {
                let shape = if self.calls {
                    self.shape(input)
                } else {
                    Shape::Unknown
                };
                let mut supplied = (input.span, shape);
                self.expr(input);
                for stage in stages {
                    let result = match &stage.kind {
                        ExprKind::Call { callee, arguments } => {
                            if crate::catalog::has_pipeline_placeholder(arguments) {
                                self.call(callee, arguments, PipeArg::Placeholder(supplied.1))
                            } else {
                                self.call(
                                    callee,
                                    arguments,
                                    PipeArg::Prepend(supplied.0, supplied.1),
                                )
                            }
                        }
                        _ => self.call(stage, &[], PipeArg::Prepend(supplied.0, supplied.1)),
                    };
                    supplied = (stage.span, result);
                }
            }
            ExprKind::Match { value, arms } => {
                self.expr(value);
                self.check_exhaustiveness(value, arms);
                let shape = self.shape(value);
                let before = self.moved.clone();
                let mut merged = HashMap::new();
                let mut results = Vec::new();
                for arm in arms {
                    self.moved = before.clone();
                    self.scopes.push(HashMap::new());
                    self.scope_spans.push(arm.span);
                    self.match_bindings(&arm.pattern, arm.pattern.span.end);
                    self.match_pattern_types(&arm.pattern, &shape);
                    if let Some(guard) = &arm.guard {
                        self.condition(guard);
                    }
                    self.expr(&arm.value);
                    results.push(self.shape(&arm.value));
                    self.scopes.pop();
                    self.scope_spans.pop();
                    merged.extend(std::mem::take(&mut self.moved));
                }
                self.moved = if arms.is_empty() { before } else { merged };
                let result = if results.iter().all(|shape| Some(shape) == results.first()) {
                    results.first().cloned().unwrap_or(Shape::Unknown)
                } else {
                    Shape::Alternatives(results)
                };
                self.expression_shapes
                    .insert((expr.span.start, expr.span.end), result);
            }
            ExprKind::Name(name) => {
                let definition = self
                    .scopes
                    .iter()
                    .rev()
                    .find_map(|scope| scope.get(name.text))
                    .map(|binding| binding.1);
                if let Some(definition) = definition
                    && self.moved.contains_key(&definition.start)
                {
                    self.error(
                        name.span,
                        "moved-value",
                        "Binding was moved out of its cell; assign it again before reading",
                    );
                }
                self.references.push(NameReference {
                    definition_module: None,
                    usage: name.span,
                    definition,
                });
            }
            ExprKind::Interpolate(parts) => {
                for part in parts {
                    if let InterpolationPart::Expr(sub) = part {
                        self.expr(sub);
                    }
                }
            }
            ExprKind::Number(_)
            | ExprKind::String(_)
            | ExprKind::Bool(_)
            | ExprKind::Null
            | ExprKind::Error => {}
        }
    }
}

/// The payload expression of a `Some(x)` call, when the callee is that builtin.
impl<'s> Checker<'s> {
    pub(super) fn some_payload<'a>(&self, expression: &'a Expr<'s>) -> Option<&'a Expr<'s>> {
        if let ExprKind::Call { callee, arguments } = &expression.kind
            && self.known_builtin(callee) == Some(Builtin::Some)
            && let [payload] = arguments.as_slice()
        {
            return Some(payload);
        }
        None
    }
}

/// Whether a `??` fallback provably cannot be the payload of `Some(x)`.
///
/// Only container kinds are compared: `Some([..])`, `Some((..))` and
/// `Some({..})` carry no `Option[T]` the typed path could check, so the
/// fallback must at least be the same kind of container. Scalars are compared
/// only against a container payload; unknown/unsupported shapes never conflict.
pub(super) fn coalesce_container_conflict(payload: &Shape, fallback: &Shape) -> bool {
    fn container_kind(shape: &Shape) -> Option<u8> {
        match shape {
            Shape::List(_) | Shape::Typed(ValueType::List(_)) => Some(0),
            Shape::Tuple(_) | Shape::Typed(ValueType::Tuple(_)) => Some(1),
            Shape::Record(_) => Some(2),
            _ => None,
        }
    }
    let Some(payload_kind) = container_kind(payload) else {
        return false;
    };
    match container_kind(fallback) {
        Some(fallback_kind) => fallback_kind != payload_kind,
        // A scalar fallback can never be a list, tuple or record.
        None => matches!(
            fallback,
            Shape::Typed(
                ValueType::Number
                    | ValueType::Int
                    | ValueType::Bool
                    | ValueType::String
                    | ValueType::Angle
                    | ValueType::Vector(_)
                    | ValueType::Matrix4
                    | ValueType::Quaternion
                    | ValueType::Null
            )
        ),
    }
}
