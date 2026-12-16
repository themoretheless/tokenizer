//! Lazy thunk evaluator, constraint checker, schema validator, anchors,
//! tabular arrays, streaming frames, and wire-safe module loader for Mica.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use crate::ast::{
    BinaryOp, CallArg, CmpOp, DocBody, Document, ElseEntries, Expr, ExprKind, FieldKey, FieldMode,
    ImportKind, ListItem, ObjEntry, Param, PredAst, SchemaEntry, StringSeg, UnaryOp,
};
use crate::diagnostic::Diagnostic;
use crate::parser::{parse, parse_stream};
use crate::regex::Regex;
use crate::span::Span;
use crate::stdlib;
use crate::value::{
    Value, encode_base64, format_duration, format_float, format_size, levenshtein,
    validate_timestamp,
};

const ANCHOR_PREFIX: &str = "\0anchor:";

/// Loads imported and amended Mica modules.
pub trait ModuleLoader {
    /// Resolves `import_path` relative to `from_file` (if any) and returns `(resolved_id, source)`.
    fn load(&self, from_file: Option<&str>, import_path: &str) -> Result<(String, String), String>;
}

/// Loads modules from the local filesystem relative to the importing file or `base_dir`.
#[derive(Debug, Clone, Default)]
pub struct FsLoader {
    pub base_dir: Option<PathBuf>,
}

impl FsLoader {
    #[must_use]
    pub fn new(base_dir: Option<PathBuf>) -> Self {
        Self { base_dir }
    }
}

impl ModuleLoader for FsLoader {
    fn load(&self, from_file: Option<&str>, import_path: &str) -> Result<(String, String), String> {
        let req = Path::new(import_path);
        let candidate = if req.is_absolute() {
            req.to_path_buf()
        } else if let Some(from) = from_file
            && let Some(parent) = Path::new(from).parent()
        {
            parent.join(req)
        } else if let Some(base) = &self.base_dir {
            base.join(req)
        } else {
            req.to_path_buf()
        };

        let canonical = std::fs::canonicalize(&candidate).unwrap_or(candidate.clone());
        let src = std::fs::read_to_string(&canonical)
            .map_err(|e| format!("cannot read `{}`: {e}", candidate.display()))?;
        Ok((canonical.display().to_string(), src))
    }
}

/// In-memory module loader for embedded configs and tests.
#[derive(Debug, Clone, Default)]
pub struct MemoryLoader {
    pub files: BTreeMap<String, String>,
}

impl MemoryLoader {
    #[must_use]
    pub fn new(files: BTreeMap<String, String>) -> Self {
        Self { files }
    }
}

impl ModuleLoader for MemoryLoader {
    fn load(&self, from_file: Option<&str>, import_path: &str) -> Result<(String, String), String> {
        let key = if let Some(from) = from_file
            && !import_path.starts_with('/')
            && let Some(dir) = Path::new(from).parent()
            && !dir.as_os_str().is_empty()
        {
            normalize_rel_path(&dir.join(import_path))
        } else {
            normalize_rel_path(Path::new(import_path))
        };

        if let Some(src) = self.files.get(&key) {
            return Ok((key, src.clone()));
        }
        if let Some(src) = self.files.get(import_path) {
            return Ok((import_path.to_owned(), src.clone()));
        }
        Err(format!("module `{import_path}` not found in memory loader"))
    }
}

/// Loader that rejects all external `import` / `amends` directives.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoopLoader;

impl ModuleLoader for NoopLoader {
    fn load(
        &self,
        _from_file: Option<&str>,
        import_path: &str,
    ) -> Result<(String, String), String> {
        Err(format!(
            "module loading is disabled; cannot load `{import_path}`"
        ))
    }
}

fn normalize_rel_path(path: &Path) -> String {
    let mut parts: Vec<String> = Vec::new();
    for comp in path.components() {
        match comp {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                if !parts.is_empty() {
                    parts.pop();
                }
            }
            std::path::Component::Normal(s) => {
                parts.push(s.to_string_lossy().into_owned());
            }
            std::path::Component::RootDir => {
                parts.push(String::new());
            }
            std::path::Component::Prefix(p) => {
                parts.push(p.as_os_str().to_string_lossy().into_owned());
            }
        }
    }
    parts.join("/")
}

/// Options controlling evaluation limits, hermeticity, external variables, and module loading.
pub struct EvalOptions {
    pub max_steps: usize,
    pub max_depth: usize,
    pub max_nodes: usize,
    pub allow_env: bool,
    pub vars: BTreeMap<String, Value>,
    pub file_name: Option<String>,
    pub loader: Option<Box<dyn ModuleLoader>>,
}

impl Default for EvalOptions {
    fn default() -> Self {
        Self {
            max_steps: 500_000,
            max_depth: 128,
            max_nodes: 500_000,
            allow_env: false,
            vars: BTreeMap::new(),
            file_name: None,
            loader: None,
        }
    }
}

impl EvalOptions {
    /// Strict sandbox preset for untrusted client-server wire payloads:
    /// tight step/depth/node limits (anti-anchor-bomb), no `env()`, no file/import I/O.
    #[must_use]
    pub fn wire_safe() -> Self {
        Self {
            max_steps: 50_000,
            max_depth: 32,
            max_nodes: 50_000,
            allow_env: false,
            vars: BTreeMap::new(),
            file_name: None,
            loader: Some(Box::new(NoopLoader)),
        }
    }
}

// ─── Internal Runtime Representation ─────────────────────────────────────────

#[derive(Clone)]
pub(crate) enum RVal {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Duration(i64),
    Size(u64),
    Timestamp(String),
    Bytes(Vec<u8>),
    String(String),
    Range {
        start: Box<RVal>,
        end: Box<RVal>,
        inclusive: bool,
    },
    List(Vec<RVal>),
    Object(Rc<ObjectThunk>),
    Constraint(Constraint),
    Func(FuncVal),
}

impl RVal {
    pub(crate) fn type_name(&self) -> &'static str {
        match self {
            Self::Null => "null",
            Self::Bool(_) => "bool",
            Self::Int(_) => "int",
            Self::Float(_) => "float",
            Self::Duration(_) => "duration",
            Self::Size(_) => "size",
            Self::Timestamp(_) => "timestamp",
            Self::Bytes(_) => "bytes",
            Self::String(_) => "text",
            Self::Range { .. } => "range",
            Self::List(_) => "list",
            Self::Object(_) => "object",
            Self::Constraint(_) => "constraint",
            Self::Func(_) => "function",
        }
    }

    pub(crate) fn from_value(v: &Value) -> Self {
        match v {
            Value::Null => Self::Null,
            Value::Bool(b) => Self::Bool(*b),
            Value::Int(n) => Self::Int(*n),
            Value::Float(f) => Self::Float(*f),
            Value::Duration(d) => Self::Duration(*d),
            Value::Size(s) => Self::Size(*s),
            Value::Timestamp(ts) => Self::Timestamp(ts.clone()),
            Value::Bytes(b) => Self::Bytes(b.clone()),
            Value::String(s) => Self::String(s.clone()),
            Value::List(xs) => Self::List(xs.iter().map(Self::from_value).collect()),
            Value::Object(entries) => {
                let mut obj = ObjectThunk::new(0);
                for (k, val) in entries {
                    obj.fields.push(FieldSlot {
                        name: k.clone(),
                        optional: false,
                        is_append: false,
                        constraints: Vec::new(),
                        value: Some(FieldThunk::Val(Self::from_value(val))),
                        cache: RefCell::new(None),
                        span: Span::empty(0),
                    });
                }
                Self::Object(Rc::new(obj))
            }
        }
    }
}

#[derive(Clone)]
pub(crate) enum FuncVal {
    Builtin(&'static str),
    Lambda {
        params: Vec<Param>,
        ret: Option<Expr>,
        body: Expr,
        env: Rc<EnvFrame>,
    },
}

#[derive(Clone)]
pub(crate) enum Constraint {
    Any,
    Null,
    Bool,
    Int,
    Float,
    Number,
    String,
    Duration,
    Size,
    Timestamp,
    Bytes,
    Literal(Value),
    Range {
        start: Box<RVal>,
        end: Box<RVal>,
        inclusive: bool,
    },
    List {
        elem: Box<Constraint>,
        preds: Vec<ConstraintPred>,
    },
    Map {
        key: Box<Constraint>,
        val: Box<Constraint>,
    },
    Union(Vec<Constraint>),
    All(Vec<Constraint>),
    Pred(ConstraintPred),
    Where {
        base: Box<Constraint>,
        pred: Expr,
        env: Rc<EnvFrame>,
    },
    Schema(Rc<SchemaDef>),
}

#[derive(Clone)]
pub(crate) enum ConstraintPred {
    Compare(CmpOp, Box<RVal>),
    Len(CmpOp, usize),
    Matches { pattern: String, regex: Regex },
    StartsWith(String),
    EndsWith(String),
    Contains(Box<RVal>),
    Unique,
}

pub(crate) struct SchemaDef {
    pub(crate) name: String,
    pub(crate) fields: Vec<SchemaFieldDef>,
    pub(crate) checks: Vec<CheckThunk>,
    pub(crate) when_checks: Vec<WhenCheckThunk>,
    pub(crate) closed: bool,
}

#[derive(Clone)]
pub(crate) struct SchemaFieldDef {
    pub(crate) name: String,
    pub(crate) optional: bool,
    pub(crate) constraints: Vec<Constraint>,
    pub(crate) default: Option<FieldThunk>,
    pub(crate) span: Span,
}

#[derive(Clone)]
pub(crate) struct CheckThunk {
    pub(crate) cond: Expr,
    pub(crate) message: Option<Expr>,
    pub(crate) env: Rc<EnvFrame>,
    pub(crate) span: Span,
}

#[derive(Clone)]
pub(crate) struct WhenCheckThunk {
    pub(crate) cond: Expr,
    pub(crate) checks: Vec<CheckThunk>,
    pub(crate) env: Rc<EnvFrame>,
    pub(crate) span: Span,
}

#[derive(Clone)]
pub(crate) struct ObjectThunk {
    pub(crate) id: u64,
    pub(crate) fields: Vec<FieldSlot>,
    pub(crate) checks: Vec<CheckThunk>,
    pub(crate) when_checks: Vec<WhenCheckThunk>,
    pub(crate) closed: bool,
    pub(crate) schema_name: Option<String>,
    pub(crate) allowed_keys: Option<Vec<String>>,
    pub(crate) super_obj: Option<Rc<ObjectThunk>>,
}

impl ObjectThunk {
    fn new(id: u64) -> Self {
        Self {
            id,
            fields: Vec::new(),
            checks: Vec::new(),
            when_checks: Vec::new(),
            closed: false,
            schema_name: None,
            allowed_keys: None,
            super_obj: None,
        }
    }

    pub(crate) fn find(&self, name: &str) -> Option<usize> {
        self.fields.iter().position(|f| f.name == name)
    }

    fn clone_fresh(&self, new_id: u64) -> Self {
        Self {
            id: new_id,
            fields: self
                .fields
                .iter()
                .map(|f| FieldSlot {
                    name: f.name.clone(),
                    optional: f.optional,
                    is_append: f.is_append,
                    constraints: f.constraints.clone(),
                    value: f.value.clone(),
                    cache: RefCell::new(None),
                    span: f.span,
                })
                .collect(),
            checks: self.checks.clone(),
            when_checks: self.when_checks.clone(),
            closed: self.closed,
            schema_name: self.schema_name.clone(),
            allowed_keys: self.allowed_keys.clone(),
            super_obj: self.super_obj.clone(),
        }
    }
}

#[derive(Clone)]
pub(crate) struct FieldSlot {
    pub(crate) name: String,
    pub(crate) optional: bool,
    pub(crate) is_append: bool,
    pub(crate) constraints: Vec<Constraint>,
    pub(crate) value: Option<FieldThunk>,
    pub(crate) cache: RefCell<Option<RVal>>,
    pub(crate) span: Span,
}

#[derive(Clone)]
pub(crate) enum FieldThunk {
    Ast {
        expr: Expr,
        env: Rc<EnvFrame>,
        super_thunk: Option<Box<FieldThunk>>,
    },
    Val(RVal),
}

pub(crate) struct EnvFrame {
    bindings: RefCell<BTreeMap<String, RVal>>,
    parent: Option<Rc<EnvFrame>>,
}

impl EnvFrame {
    pub(crate) fn new(parent: Option<Rc<EnvFrame>>) -> Rc<Self> {
        Rc::new(Self {
            bindings: RefCell::new(BTreeMap::new()),
            parent,
        })
    }

    pub(crate) fn insert(&self, name: impl Into<String>, val: RVal) {
        self.bindings.borrow_mut().insert(name.into(), val);
    }

    pub(crate) fn get(&self, name: &str) -> Option<RVal> {
        if let Some(v) = self.bindings.borrow().get(name) {
            return Some(v.clone());
        }
        let mut cur = self.parent.as_ref().map(Rc::clone);
        while let Some(frame) = cur {
            if let Some(v) = frame.bindings.borrow().get(name) {
                return Some(v.clone());
            }
            cur = frame.parent.as_ref().map(Rc::clone);
        }
        None
    }

    /// Searches only non-root (local lexical) frames, stopping before the global builtins frame.
    pub(crate) fn get_local(&self, name: &str) -> Option<RVal> {
        self.parent.as_ref()?;
        if let Some(v) = self.bindings.borrow().get(name) {
            return Some(v.clone());
        }
        let mut cur = self.parent.as_ref().map(Rc::clone);
        while let Some(frame) = cur {
            if frame.parent.is_none() {
                break;
            }
            if let Some(v) = frame.bindings.borrow().get(name) {
                return Some(v.clone());
            }
            cur = frame.parent.as_ref().map(Rc::clone);
        }
        None
    }

    /// Searches only the root global frame.
    pub(crate) fn get_global(&self, name: &str) -> Option<RVal> {
        let mut cur_opt = Some(self);
        while let Some(cur) = cur_opt {
            if cur.parent.is_none() {
                return cur.bindings.borrow().get(name).cloned();
            }
            cur_opt = cur.parent.as_deref();
        }
        None
    }
}

#[derive(Clone)]
pub(crate) struct EvalCtx {
    pub(crate) self_obj: Option<Rc<ObjectThunk>>,
    pub(crate) super_obj: Option<Rc<ObjectThunk>>,
    pub(crate) super_thunk: Option<FieldThunk>,
    pub(crate) file_id: Option<String>,
}

impl EvalCtx {
    fn root(file_id: Option<String>) -> Self {
        Self {
            self_obj: None,
            super_obj: None,
            super_thunk: None,
            file_id,
        }
    }
}

pub(crate) struct Evaluator {
    pub(crate) options: EvalOptions,
    steps: usize,
    depth: usize,
    nodes: usize,
    next_obj_id: u64,
    eval_stack: Vec<(u64, String)>,
    module_cache: BTreeMap<String, RVal>,
    loading_stack: Vec<String>,
    pub(crate) diagnostics: Vec<Diagnostic>,
}

// ─── Public Entry Points ─────────────────────────────────────────────────────

/// Evaluates a Mica source string using default options.
pub fn eval_str(source: &str) -> Result<Value, Vec<Diagnostic>> {
    eval_with_options(source, EvalOptions::default())
}

/// Evaluates a Mica file from disk with relative module resolution.
pub fn eval_file(path: &Path) -> Result<Value, Vec<Diagnostic>> {
    let mut opts = EvalOptions {
        file_name: Some(path.display().to_string()),
        loader: Some(Box::new(FsLoader::new(
            path.parent().map(Path::to_path_buf),
        ))),
        ..EvalOptions::default()
    };
    let source = std::fs::read_to_string(path).map_err(|e| {
        vec![Diagnostic::error(
            "import-error",
            format!("cannot read `{}`: {e}", path.display()),
        )]
    })?;
    if let Ok(canon) = std::fs::canonicalize(path) {
        opts.file_name = Some(canon.display().to_string());
    }
    eval_with_options(&source, opts)
}

/// Evaluates a Mica source string with explicit [`EvalOptions`].
pub fn eval_with_options(source: &str, options: EvalOptions) -> Result<Value, Vec<Diagnostic>> {
    let mut evaluator = Evaluator::new(options);
    let root_file = evaluator.options.file_name.clone();
    let rval = evaluator.eval_module_source(source, root_file.as_deref())?;
    let val = evaluator.manifest_value(&rval, "").map_err(|d| {
        vec![if d.file.is_none() {
            if let Some(f) = &root_file {
                d.with_file(f)
            } else {
                d
            }
        } else {
            d
        }]
    })?;
    if !evaluator.diagnostics.is_empty() {
        return Err(evaluator.diagnostics);
    }
    Ok(val)
}

/// Evaluates a `---`-separated stream of Mica frames, carrying `@type`, `schema`,
/// `let`, `fn`, and `&anchor` declarations from earlier frames into later frames.
pub fn eval_stream(source: &str, options: EvalOptions) -> Result<Vec<Value>, Vec<Diagnostic>> {
    let parsed = parse_stream(source);
    if !parsed.diagnostics.is_empty() {
        return Err(parsed.diagnostics);
    }
    let mut evaluator = Evaluator::new(options);
    let shared_env = EnvFrame::new(Some(evaluator.base_env()));
    let file_id = evaluator.options.file_name.clone();
    let mut out = Vec::with_capacity(parsed.stream.documents.len());
    for doc in &parsed.stream.documents {
        let frame_env = EnvFrame::new(Some(Rc::clone(&shared_env)));
        let rval = evaluator
            .eval_document_in_env(doc, file_id.as_deref(), &frame_env, Some(&shared_env))
            .map_err(|d| vec![d])?;
        let val = evaluator.manifest_value(&rval, "").map_err(|d| vec![d])?;
        out.push(val);
    }
    Ok(out)
}

/// Validates an untrusted client/server `payload_src` against `schema_name` defined in `schema_src`.
pub fn validate_payload(
    payload_src: &str,
    schema_src: &str,
    schema_name: &str,
    options: EvalOptions,
) -> Result<Value, Vec<Diagnostic>> {
    let schema_parsed = parse(schema_src);
    if !schema_parsed.diagnostics.is_empty() {
        return Err(schema_parsed.diagnostics);
    }
    let schema_doc = schema_parsed.document.expect("schema doc");

    let payload_parsed = parse(payload_src);
    if !payload_parsed.diagnostics.is_empty() {
        return Err(payload_parsed.diagnostics);
    }
    let payload_doc = payload_parsed.document.expect("payload doc");

    let mut evaluator = Evaluator::new(options);
    let schema_env = EnvFrame::new(Some(evaluator.base_env()));
    let ctx = EvalCtx::root(evaluator.options.file_name.clone());

    if let DocBody::Entries(entries) = &schema_doc.body {
        evaluator
            .eval_decls_into_env(entries, &schema_env, &ctx)
            .map_err(|d| vec![d])?;
    } else if let DocBody::Expr { decls, .. } = &schema_doc.body {
        evaluator
            .eval_decls_into_env(decls, &schema_env, &ctx)
            .map_err(|d| vec![d])?;
    }

    let Some(RVal::Constraint(Constraint::Schema(schema_def))) = schema_env.get(schema_name) else {
        return Err(vec![Diagnostic::error(
            "undefined-variable",
            format!("schema `{schema_name}` not found"),
        )]);
    };

    let payload_env = EnvFrame::new(Some(Rc::clone(&schema_env)));
    let rval = evaluator
        .eval_document_in_env(
            &payload_doc,
            evaluator.options.file_name.clone().as_deref(),
            &payload_env,
            None,
        )
        .map_err(|d| vec![d])?;

    let RVal::Object(obj) = rval else {
        return Err(vec![Diagnostic::error(
            "type-error",
            format!(
                "payload for schema `{schema_name}` must be an object, got {}",
                rval.type_name()
            ),
        )]);
    };

    let applied = evaluator
        .apply_schema(&schema_def, &obj, &ctx, payload_doc.span)
        .map_err(|d| vec![d])?;
    evaluator
        .manifest_value(&RVal::Object(applied), "")
        .map_err(|d| vec![d])
}

/// Parses, evaluates, and validates a Mica source string without returning the value.
pub fn check_str(source: &str) -> Result<(), Vec<Diagnostic>> {
    eval_str(source).map(|_| ())
}

/// Parses, evaluates, and validates a Mica file without returning the value.
pub fn check_file(path: &Path) -> Result<(), Vec<Diagnostic>> {
    eval_file(path).map(|_| ())
}

// ─── Evaluator Core ──────────────────────────────────────────────────────────

impl Evaluator {
    fn new(options: EvalOptions) -> Self {
        let steps = options.max_steps;
        let nodes = options.max_nodes;
        Self {
            options,
            steps,
            depth: 0,
            nodes,
            next_obj_id: 1,
            eval_stack: Vec::new(),
            module_cache: BTreeMap::new(),
            loading_stack: Vec::new(),
            diagnostics: Vec::new(),
        }
    }

    fn alloc_id(&mut self) -> u64 {
        let id = self.next_obj_id;
        self.next_obj_id += 1;
        id
    }

    fn tick(&mut self, span: Span) -> Result<(), Diagnostic> {
        if self.steps == 0 {
            return Err(Diagnostic::error(
                "budget-exceeded",
                format!(
                    "evaluation step budget ({}) exceeded",
                    self.options.max_steps
                ),
            )
            .with_span(span));
        }
        self.steps -= 1;
        Ok(())
    }

    fn tick_node(&mut self) -> Result<(), Diagnostic> {
        if self.nodes == 0 {
            return Err(Diagnostic::error(
                "budget-exceeded",
                format!(
                    "materialized node budget ({}) exceeded (possible anchor/expansion bomb)",
                    self.options.max_nodes
                ),
            ));
        }
        self.nodes -= 1;
        Ok(())
    }

    fn enter_depth(&mut self, span: Span) -> Result<(), Diagnostic> {
        if self.depth >= self.options.max_depth {
            return Err(Diagnostic::error(
                "budget-exceeded",
                format!(
                    "maximum evaluation recursion depth ({}) exceeded",
                    self.options.max_depth
                ),
            )
            .with_span(span));
        }
        self.depth += 1;
        Ok(())
    }

    fn leave_depth(&mut self) {
        self.depth = self.depth.saturating_sub(1);
    }

    fn base_env(&self) -> Rc<EnvFrame> {
        let env = EnvFrame::new(None);
        let types: &[(&str, Constraint)] = &[
            ("Any", Constraint::Any),
            ("any", Constraint::Any),
            ("Null", Constraint::Null),
            ("null", Constraint::Null),
            ("Bool", Constraint::Bool),
            ("bool", Constraint::Bool),
            ("Int", Constraint::Int),
            ("int", Constraint::Int),
            ("Float", Constraint::Float),
            ("float", Constraint::Float),
            ("Number", Constraint::Number),
            ("number", Constraint::Number),
            ("String", Constraint::String),
            ("text", Constraint::String),
            ("Duration", Constraint::Duration),
            ("duration", Constraint::Duration),
            ("Size", Constraint::Size),
            ("size", Constraint::Size),
            ("Timestamp", Constraint::Timestamp),
            ("timestamp", Constraint::Timestamp),
            ("Bytes", Constraint::Bytes),
            ("bytes", Constraint::Bytes),
        ];
        for (name, c) in types {
            env.insert(*name, RVal::Constraint(c.clone()));
        }
        env.insert(
            "List",
            RVal::Constraint(Constraint::List {
                elem: Box::new(Constraint::Any),
                preds: Vec::new(),
            }),
        );
        env.insert(
            "Map",
            RVal::Constraint(Constraint::Map {
                key: Box::new(Constraint::String),
                val: Box::new(Constraint::Any),
            }),
        );
        for name in stdlib::BUILTIN_NAMES {
            if *name == "any" {
                continue;
            }
            env.insert(*name, RVal::Func(FuncVal::Builtin(name)));
        }
        env
    }

    fn load_module(
        &mut self,
        from_file: Option<&str>,
        path: &str,
        span: Span,
    ) -> Result<RVal, Diagnostic> {
        let loader: &dyn ModuleLoader = match &self.options.loader {
            Some(l) => l.as_ref(),
            None => &NoopLoader,
        };
        let (resolved_id, src) = loader
            .load(from_file, path)
            .map_err(|msg| Diagnostic::error("import-error", msg).with_span(span))?;

        if let Some(cached) = self.module_cache.get(&resolved_id) {
            return Ok(cached.clone());
        }
        if self.loading_stack.contains(&resolved_id) {
            let mut chain = self.loading_stack.clone();
            chain.push(resolved_id);
            return Err(Diagnostic::error(
                "cyclic-reference",
                format!("cyclic module import detected: {}", chain.join(" -> ")),
            )
            .with_span(span));
        }

        self.loading_stack.push(resolved_id.clone());
        let res = self
            .eval_module_source(&src, Some(&resolved_id))
            .map_err(|mut diags| {
                let first = diags.drain(..).next().unwrap_or_else(|| {
                    Diagnostic::error("import-error", "failed to evaluate module")
                });
                first.with_note(format!("while loading module `{resolved_id}`"))
            });
        self.loading_stack.pop();

        let val = res?;
        self.module_cache.insert(resolved_id, val.clone());
        Ok(val)
    }

    fn eval_module_source(
        &mut self,
        source: &str,
        file_id: Option<&str>,
    ) -> Result<RVal, Vec<Diagnostic>> {
        let parsed = parse(source);
        if !parsed.diagnostics.is_empty() {
            let diags = parsed
                .diagnostics
                .into_iter()
                .map(|d| {
                    if d.file.is_none()
                        && let Some(f) = file_id
                    {
                        d.with_file(f)
                    } else {
                        d
                    }
                })
                .collect();
            return Err(diags);
        }
        let doc = parsed.document.expect("parser always returns document");
        let env = EnvFrame::new(Some(self.base_env()));
        self.eval_document_in_env(&doc, file_id, &env, None)
            .map_err(|d| {
                vec![if d.file.is_none() {
                    if let Some(f) = file_id {
                        d.with_file(f)
                    } else {
                        d
                    }
                } else {
                    d
                }]
            })
    }

    fn eval_document_in_env(
        &mut self,
        doc: &Document,
        file_id: Option<&str>,
        env: &Rc<EnvFrame>,
        export_shared_env: Option<&Rc<EnvFrame>>,
    ) -> Result<RVal, Diagnostic> {
        let ctx = EvalCtx::root(file_id.map(str::to_owned));

        for imp in &doc.imports {
            let mod_val = self.load_module(file_id, &imp.path, imp.span)?;
            match &imp.kind {
                ImportKind::Alias(alias) => {
                    env.insert(alias.clone(), mod_val);
                }
                ImportKind::Named(items) => {
                    let RVal::Object(obj) = mod_val else {
                        return Err(Diagnostic::error(
                            "import-error",
                            format!("cannot destructure non-object module `{}`", imp.path),
                        )
                        .with_span(imp.span));
                    };
                    for (name, alias) in items {
                        let val = self.force_field(&obj, name, &ctx, imp.span)?;
                        let target = alias.as_deref().unwrap_or(name.as_str());
                        env.insert(target, val);
                    }
                }
            }
        }

        let mut body_val = match &doc.body {
            DocBody::Entries(entries) => {
                let obj = self.build_object_with_env(entries, env, &ctx)?;
                if let Some(shared) = export_shared_env {
                    self.export_stream_decls(entries, env, shared)?;
                }
                RVal::Object(obj)
            }
            DocBody::Expr { decls, expr } => {
                self.eval_decls_into_env(decls, env, &ctx)?;
                if let Some(shared) = export_shared_env {
                    self.export_stream_decls(decls, env, shared)?;
                }
                self.eval_expr(expr, env, &ctx)?
            }
        };

        if let Some(amends) = &doc.amends {
            let base = self.load_module(file_id, &amends.path, amends.span)?;
            let RVal::Object(base_obj) = base else {
                return Err(Diagnostic::error(
                    "type-error",
                    format!(
                        "`extends`/`amends` target `{}` must evaluate to an object",
                        amends.path
                    ),
                )
                .with_span(amends.span));
            };
            let RVal::Object(overlay_obj) = body_val else {
                return Err(Diagnostic::error(
                    "type-error",
                    "document using `extends`/`amends` must evaluate to an object",
                )
                .with_span(doc.span));
            };
            body_val = RVal::Object(self.merge_objects(&base_obj, &overlay_obj, &ctx)?);
        }

        if let Some(schema_expr) = &doc.as_schema {
            let sval = self.eval_expr(schema_expr, env, &ctx)?;
            let Constraint::Schema(s_def) = self.rval_to_constraint(sval, schema_expr.span)? else {
                return Err(Diagnostic::error(
                    "type-error",
                    "`as` target must be a schema or `@type`",
                )
                .with_span(schema_expr.span));
            };
            let RVal::Object(obj) = body_val else {
                return Err(Diagnostic::error(
                    "type-error",
                    "document using `as` must evaluate to an object",
                )
                .with_span(doc.span));
            };
            body_val = RVal::Object(self.apply_schema(&s_def, &obj, &ctx, schema_expr.span)?);
        }

        Ok(body_val)
    }

    fn export_stream_decls(
        &mut self,
        entries: &[ObjEntry],
        from_env: &Rc<EnvFrame>,
        shared_env: &Rc<EnvFrame>,
    ) -> Result<(), Diagnostic> {
        for entry in entries {
            match entry {
                ObjEntry::TypeDecl { name, .. }
                | ObjEntry::Schema { name, .. }
                | ObjEntry::Let { name, .. }
                | ObjEntry::Fn { name, .. } => {
                    if let Some(v) = from_env.get_local(name) {
                        shared_env.insert(name.clone(), v);
                    }
                }
                ObjEntry::Anchor { name, .. } => {
                    let key = format!("{ANCHOR_PREFIX}{name}");
                    if let Some(v) = from_env.get_local(&key) {
                        shared_env.insert(key, v);
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn eval_decls_into_env(
        &mut self,
        decls: &[ObjEntry],
        env: &Rc<EnvFrame>,
        ctx: &EvalCtx,
    ) -> Result<(), Diagnostic> {
        for entry in decls {
            if let ObjEntry::Fn {
                name,
                params,
                ret,
                body,
                ..
            } = entry
            {
                env.insert(
                    name.clone(),
                    RVal::Func(FuncVal::Lambda {
                        params: params.clone(),
                        ret: ret.clone(),
                        body: body.clone(),
                        env: Rc::clone(env),
                    }),
                );
            }
        }
        for entry in decls {
            match entry {
                ObjEntry::Let {
                    name,
                    constraint,
                    value,
                    span,
                } => {
                    let val = self.eval_expr(value, env, ctx)?;
                    if let Some(c_expr) = constraint {
                        let c = self.eval_as_constraint(c_expr, env, ctx)?;
                        self.check_constraint(&val, &c, name, *span, ctx)?;
                    }
                    env.insert(name.clone(), val);
                }
                ObjEntry::Schema {
                    name,
                    extends,
                    entries,
                    ..
                } => {
                    let schema = self.eval_schema_def(name, extends, entries, env, ctx)?;
                    env.insert(name.clone(), RVal::Constraint(Constraint::Schema(schema)));
                }
                ObjEntry::TypeDecl { name, fields, .. } => {
                    let schema = self.eval_schema_def(name, &[], fields, env, ctx)?;
                    env.insert(name.clone(), RVal::Constraint(Constraint::Schema(schema)));
                }
                ObjEntry::Anchor { name, value, .. } => {
                    let val = self.eval_expr(value, env, ctx)?;
                    env.insert(format!("{ANCHOR_PREFIX}{name}"), val);
                }
                ObjEntry::Fn { .. } => {}
                _ => {}
            }
        }
        Ok(())
    }

    fn eval_schema_def(
        &mut self,
        name: &str,
        extends: &[Expr],
        entries: &[SchemaEntry],
        env: &Rc<EnvFrame>,
        ctx: &EvalCtx,
    ) -> Result<Rc<SchemaDef>, Diagnostic> {
        let mut fields: Vec<SchemaFieldDef> = Vec::new();
        let mut checks: Vec<CheckThunk> = Vec::new();
        let mut when_checks: Vec<WhenCheckThunk> = Vec::new();
        let mut closed = true;

        for parent_expr in extends {
            let parent_val = self.eval_expr(parent_expr, env, ctx)?;
            let Constraint::Schema(parent_schema) =
                self.rval_to_constraint(parent_val, parent_expr.span)?
            else {
                return Err(
                    Diagnostic::error("type-error", "`extends` target must be a schema")
                        .with_span(parent_expr.span),
                );
            };
            if !parent_schema.closed {
                closed = false;
            }
            for pf in &parent_schema.fields {
                if let Some(idx) = fields.iter().position(|f| f.name == pf.name) {
                    fields[idx].constraints.extend(pf.constraints.clone());
                    if pf.default.is_some() {
                        fields[idx].default = pf.default.clone();
                    }
                    fields[idx].optional = fields[idx].optional && pf.optional;
                } else {
                    fields.push(pf.clone());
                }
            }
            checks.extend(parent_schema.checks.clone());
            when_checks.extend(parent_schema.when_checks.clone());
        }

        for se in entries {
            match se {
                SchemaEntry::Open { .. } => closed = false,
                SchemaEntry::Check {
                    cond,
                    message,
                    span,
                } => {
                    checks.push(CheckThunk {
                        cond: cond.clone(),
                        message: message.clone(),
                        env: Rc::clone(env),
                        span: *span,
                    });
                }
                SchemaEntry::When {
                    cond,
                    checks: inner,
                    span,
                } => {
                    let mut list = Vec::new();
                    for item in inner {
                        if let SchemaEntry::Check {
                            cond: ic,
                            message: im,
                            span: ispan,
                        } = item
                        {
                            list.push(CheckThunk {
                                cond: ic.clone(),
                                message: im.clone(),
                                env: Rc::clone(env),
                                span: *ispan,
                            });
                        }
                    }
                    when_checks.push(WhenCheckThunk {
                        cond: cond.clone(),
                        checks: list,
                        env: Rc::clone(env),
                        span: *span,
                    });
                }
                SchemaEntry::Field {
                    name: fname,
                    optional,
                    constraint,
                    default,
                    span,
                    ..
                } => {
                    let mut c_list = Vec::new();
                    if let Some(ce) = constraint {
                        c_list.push(self.eval_as_constraint(ce, env, ctx)?);
                    }
                    // Handle bare enum defaults like `role: admin | user = user`
                    let def_thunk = default.as_ref().map(|d| {
                        let resolved_expr = match &d.kind {
                            ExprKind::Ident(ident)
                                if env.get(ident).is_none()
                                    && c_list
                                        .iter()
                                        .any(|c| constraint_allows_literal_str(c, ident)) =>
                            {
                                Expr::new(ExprKind::String(ident.clone()), d.span)
                            }
                            _ => d.clone(),
                        };
                        FieldThunk::Ast {
                            expr: resolved_expr,
                            env: Rc::clone(env),
                            super_thunk: None,
                        }
                    });
                    if let Some(idx) = fields.iter().position(|f| f.name == *fname) {
                        fields[idx].constraints.extend(c_list);
                        fields[idx].optional = *optional;
                        if def_thunk.is_some() {
                            fields[idx].default = def_thunk;
                        }
                    } else {
                        fields.push(SchemaFieldDef {
                            name: fname.clone(),
                            optional: *optional,
                            constraints: c_list,
                            default: def_thunk,
                            span: *span,
                        });
                    }
                }
            }
        }

        Ok(Rc::new(SchemaDef {
            name: name.to_owned(),
            fields,
            checks,
            when_checks,
            closed,
        }))
    }

    fn build_object(
        &mut self,
        entries: &[ObjEntry],
        parent_env: &Rc<EnvFrame>,
        ctx: &EvalCtx,
    ) -> Result<Rc<ObjectThunk>, Diagnostic> {
        let local_env = EnvFrame::new(Some(Rc::clone(parent_env)));
        self.build_object_with_env(entries, &local_env, ctx)
    }

    fn build_object_with_env(
        &mut self,
        entries: &[ObjEntry],
        local_env: &Rc<EnvFrame>,
        ctx: &EvalCtx,
    ) -> Result<Rc<ObjectThunk>, Diagnostic> {
        let id = self.alloc_id();
        let mut obj = ObjectThunk::new(id);

        for entry in entries {
            if let ObjEntry::Fn {
                name,
                params,
                ret,
                body,
                ..
            } = entry
            {
                local_env.insert(
                    name.clone(),
                    RVal::Func(FuncVal::Lambda {
                        params: params.clone(),
                        ret: ret.clone(),
                        body: body.clone(),
                        env: Rc::clone(local_env),
                    }),
                );
            }
        }

        let mut is_block_flag: Vec<bool> = Vec::new();
        let mut pending_schemas: Vec<(Expr, Span)> = Vec::new();
        self.populate_object_entries(
            entries,
            local_env,
            ctx,
            &mut obj,
            &mut is_block_flag,
            &mut pending_schemas,
        )?;

        let mut obj_rc = Rc::new(obj);
        for (schema_expr, span) in pending_schemas {
            let sval = self.eval_expr(&schema_expr, local_env, ctx)?;
            let Constraint::Schema(s_def) = self.rval_to_constraint(sval, schema_expr.span)? else {
                return Err(Diagnostic::error(
                    "type-error",
                    "`as` target must be a schema or `@type`",
                )
                .with_span(span));
            };
            obj_rc = self.apply_schema(&s_def, &obj_rc, ctx, span)?;
        }
        Ok(obj_rc)
    }

    fn populate_object_entries(
        &mut self,
        entries: &[ObjEntry],
        env: &Rc<EnvFrame>,
        ctx: &EvalCtx,
        obj: &mut ObjectThunk,
        is_block_flag: &mut Vec<bool>,
        pending_schemas: &mut Vec<(Expr, Span)>,
    ) -> Result<(), Diagnostic> {
        for entry in entries {
            match entry {
                ObjEntry::Fn { .. } => {}
                ObjEntry::AsSchema { schema, span } => {
                    pending_schemas.push((schema.clone(), *span));
                }
                ObjEntry::Anchor { name, value, .. } => {
                    let val = self.eval_expr(value, env, ctx)?;
                    env.insert(format!("{ANCHOR_PREFIX}{name}"), val);
                }
                ObjEntry::TypeDecl { name, fields, .. } => {
                    let schema = self.eval_schema_def(name, &[], fields, env, ctx)?;
                    env.insert(name.clone(), RVal::Constraint(Constraint::Schema(schema)));
                }
                ObjEntry::Let {
                    name,
                    constraint,
                    value,
                    span,
                } => {
                    let val = self.eval_expr(value, env, ctx)?;
                    if let Some(c_expr) = constraint {
                        let c = self.eval_as_constraint(c_expr, env, ctx)?;
                        self.check_constraint(&val, &c, name, *span, ctx)?;
                    }
                    env.insert(name.clone(), val);
                }
                ObjEntry::Schema {
                    name,
                    extends,
                    entries: sentries,
                    ..
                } => {
                    let schema = self.eval_schema_def(name, extends, sentries, env, ctx)?;
                    env.insert(name.clone(), RVal::Constraint(Constraint::Schema(schema)));
                }
                ObjEntry::Check {
                    cond,
                    message,
                    span,
                } => {
                    obj.checks.push(CheckThunk {
                        cond: cond.clone(),
                        message: message.clone(),
                        env: Rc::clone(env),
                        span: *span,
                    });
                }
                ObjEntry::Spread { expr, span } => {
                    let spread_val = self.eval_expr(expr, env, ctx)?;
                    let RVal::Object(spread_obj) = spread_val else {
                        return Err(Diagnostic::error(
                            "type-error",
                            format!(
                                "spread `...` in object requires object, got {}",
                                spread_val.type_name()
                            ),
                        )
                        .with_span(*span));
                    };
                    for sf in &spread_obj.fields {
                        self.insert_or_merge_field_slot(obj, is_block_flag, sf.clone(), true, ctx)?;
                    }
                    obj.checks.extend(spread_obj.checks.clone());
                    obj.when_checks.extend(spread_obj.when_checks.clone());
                }
                ObjEntry::If {
                    cond,
                    then_entries,
                    else_branch,
                    ..
                } => {
                    let cval = self.eval_expr(cond, env, ctx)?;
                    let b = match cval {
                        RVal::Bool(b) => b,
                        other => {
                            return Err(Diagnostic::error(
                                "type-error",
                                format!("condition must be bool, got {}", other.type_name()),
                            )
                            .with_span(cond.span));
                        }
                    };
                    if b {
                        self.populate_object_entries(
                            then_entries,
                            env,
                            ctx,
                            obj,
                            is_block_flag,
                            pending_schemas,
                        )?;
                    } else if let Some(eb) = else_branch {
                        match eb.as_ref() {
                            ElseEntries::Block(else_entries) => {
                                self.populate_object_entries(
                                    else_entries,
                                    env,
                                    ctx,
                                    obj,
                                    is_block_flag,
                                    pending_schemas,
                                )?;
                            }
                            ElseEntries::If(nested_if) => {
                                self.populate_object_entries(
                                    std::slice::from_ref(nested_if.as_ref()),
                                    env,
                                    ctx,
                                    obj,
                                    is_block_flag,
                                    pending_schemas,
                                )?;
                            }
                        }
                    }
                }
                ObjEntry::For {
                    key_var,
                    val_var,
                    iter,
                    filter,
                    key_expr,
                    val_expr,
                    block_entries,
                    span,
                } => {
                    let items = self.eval_iterable(iter, env, ctx)?;
                    for (k_opt, v) in items {
                        let loop_env = EnvFrame::new(Some(Rc::clone(env)));
                        if let Some(kname) = key_var {
                            loop_env.insert(kname.clone(), k_opt.unwrap_or(RVal::Null));
                        }
                        loop_env.insert(val_var.clone(), v);
                        if let Some(f_expr) = filter {
                            let fval = self.eval_expr(f_expr, &loop_env, ctx)?;
                            let RVal::Bool(keep) = fval else {
                                return Err(Diagnostic::error(
                                    "type-error",
                                    format!(
                                        "`for ... if` filter must be bool, got {}",
                                        fval.type_name()
                                    ),
                                )
                                .with_span(f_expr.span));
                            };
                            if !keep {
                                continue;
                            }
                        }
                        if let (Some(ke), Some(ve)) = (key_expr, val_expr) {
                            let key_name = self.eval_field_key(ke, &loop_env, ctx)?;
                            let slot = FieldSlot {
                                name: key_name,
                                optional: false,
                                is_append: false,
                                constraints: Vec::new(),
                                value: Some(FieldThunk::Ast {
                                    expr: ve.clone(),
                                    env: loop_env,
                                    super_thunk: None,
                                }),
                                cache: RefCell::new(None),
                                span: *span,
                            };
                            self.insert_or_merge_field_slot(obj, is_block_flag, slot, false, ctx)?;
                        } else {
                            self.populate_object_entries(
                                block_entries,
                                &loop_env,
                                ctx,
                                obj,
                                is_block_flag,
                                pending_schemas,
                            )?;
                        }
                    }
                }
                ObjEntry::Field {
                    path,
                    optional,
                    mode,
                    anchor,
                    constraint,
                    value,
                    span,
                } => {
                    let first_name = self.eval_field_key(&path[0], env, ctx)?;
                    if path.len() > 1 {
                        let nested_entry = ObjEntry::Field {
                            path: path[1..].to_vec(),
                            optional: *optional,
                            mode: *mode,
                            anchor: anchor.clone(),
                            constraint: constraint.clone(),
                            value: value.clone(),
                            span: *span,
                        };
                        let nested_obj = self.build_object(&[nested_entry], env, ctx)?;
                        let slot = FieldSlot {
                            name: first_name,
                            optional: false,
                            is_append: false,
                            constraints: Vec::new(),
                            value: Some(FieldThunk::Val(RVal::Object(nested_obj))),
                            cache: RefCell::new(None),
                            span: *span,
                        };
                        self.insert_or_merge_field_slot(obj, is_block_flag, slot, true, ctx)?;
                    } else {
                        let mut constraints = Vec::new();
                        if let Some(ce) = constraint {
                            constraints.push(self.eval_as_constraint(ce, env, ctx)?);
                        }
                        let mut thunk = value.as_ref().map(|e| FieldThunk::Ast {
                            expr: e.clone(),
                            env: Rc::clone(env),
                            super_thunk: None,
                        });
                        if let Some(anc_name) = anchor
                            && let Some(val_expr) = value
                        {
                            let v = self.eval_expr(val_expr, env, ctx)?;
                            env.insert(format!("{ANCHOR_PREFIX}{anc_name}"), v.clone());
                            thunk = Some(FieldThunk::Val(v));
                        }
                        if constraint.is_none()
                            && *mode == FieldMode::Expr
                            && let Some(val_expr) = value
                            && is_likely_constraint_expr(val_expr)
                            && !expr_uses_self_or_super(val_expr)
                            && let Ok(RVal::Constraint(c)) = self.eval_expr(val_expr, env, ctx)
                        {
                            constraints.push(c);
                            thunk = None;
                        }
                        let is_block = *mode == FieldMode::Block
                            || matches!(value.as_ref().map(|e| &e.kind), Some(ExprKind::Object(_)));
                        let slot = FieldSlot {
                            name: first_name,
                            optional: *optional,
                            is_append: *mode == FieldMode::Append,
                            constraints,
                            value: thunk,
                            cache: RefCell::new(None),
                            span: *span,
                        };
                        self.insert_or_merge_field_slot(obj, is_block_flag, slot, is_block, ctx)?;
                    }
                }
            }
        }
        Ok(())
    }

    fn insert_or_merge_field_slot(
        &mut self,
        obj: &mut ObjectThunk,
        is_block_flag: &mut Vec<bool>,
        mut new_slot: FieldSlot,
        new_is_block: bool,
        ctx: &EvalCtx,
    ) -> Result<(), Diagnostic> {
        if let Some(idx) = obj.find(&new_slot.name) {
            if is_block_flag[idx] && new_is_block {
                let old_slot = &mut obj.fields[idx];
                let old_val = old_slot
                    .value
                    .take()
                    .map(|t| {
                        self.eval_thunk(&t, &EvalCtx::root(ctx.file_id.clone()), old_slot.span)
                    })
                    .transpose()?;
                let new_val = new_slot
                    .value
                    .take()
                    .map(|t| {
                        self.eval_thunk(&t, &EvalCtx::root(ctx.file_id.clone()), new_slot.span)
                    })
                    .transpose()?;
                if let (Some(RVal::Object(a)), Some(RVal::Object(b))) = (old_val, new_val) {
                    let merged = self.merge_objects(&a, &b, ctx)?;
                    old_slot.value = Some(FieldThunk::Val(RVal::Object(merged)));
                    old_slot.constraints.extend(new_slot.constraints);
                    return Ok(());
                }
            }
            return Err(Diagnostic::error(
                "duplicate-field",
                format!("duplicate field `{}` in object", new_slot.name),
            )
            .with_span(new_slot.span));
        }
        obj.fields.push(new_slot);
        is_block_flag.push(new_is_block);
        Ok(())
    }

    fn eval_field_key(
        &mut self,
        key: &FieldKey,
        env: &Rc<EnvFrame>,
        ctx: &EvalCtx,
    ) -> Result<String, Diagnostic> {
        match key {
            FieldKey::Ident(s, _) | FieldKey::Str(s, _) => Ok(s.clone()),
            FieldKey::Interp(segs, span) => self.eval_interpolated(segs, env, ctx, *span),
            FieldKey::Computed(expr, span) => {
                let val = self.eval_expr(expr, env, ctx)?;
                match val {
                    RVal::String(s) => Ok(s),
                    other => Err(Diagnostic::error(
                        "type-error",
                        format!("computed field key must be text, got {}", other.type_name()),
                    )
                    .with_span(*span)),
                }
            }
        }
    }

    fn eval_interpolated(
        &mut self,
        segs: &[StringSeg],
        env: &Rc<EnvFrame>,
        ctx: &EvalCtx,
        span: Span,
    ) -> Result<String, Diagnostic> {
        let mut out = String::new();
        for seg in segs {
            match seg {
                StringSeg::Literal(s) => out.push_str(s),
                StringSeg::Interp(expr) => {
                    let val = self.eval_expr(expr, env, ctx)?;
                    let concrete = self.manifest_value(&val, "")?;
                    match concrete {
                        Value::Object(_) | Value::List(_) => {
                            return Err(Diagnostic::error(
                                "type-error",
                                format!(
                                    "cannot interpolate {} directly into text",
                                    concrete.type_name()
                                ),
                            )
                            .with_span(span));
                        }
                        scalar => out.push_str(&scalar.display_string()),
                    }
                }
            }
        }
        Ok(out)
    }

    // ─── Thunk Forcing, Deep Merge & Unification ─────────────────────────────

    pub(crate) fn force_field(
        &mut self,
        obj: &Rc<ObjectThunk>,
        field_name: &str,
        ctx: &EvalCtx,
        access_span: Span,
    ) -> Result<RVal, Diagnostic> {
        let Some(idx) = obj.find(field_name) else {
            return Err(Diagnostic::error(
                "undefined-field",
                format!("field `{field_name}` does not exist on object"),
            )
            .with_span(access_span));
        };
        self.force_slot(obj, idx, ctx, access_span)
    }

    fn force_slot(
        &mut self,
        obj: &Rc<ObjectThunk>,
        idx: usize,
        _ctx: &EvalCtx,
        access_span: Span,
    ) -> Result<RVal, Diagnostic> {
        let slot = &obj.fields[idx];
        if let Some(cached) = slot.cache.borrow().as_ref() {
            return Ok(cached.clone());
        }

        let key = (obj.id, slot.name.clone());
        if let Some(pos) = self.eval_stack.iter().position(|entry| entry == &key) {
            let mut cycle: Vec<&str> = self.eval_stack[pos..]
                .iter()
                .map(|(_, f)| f.as_str())
                .collect();
            cycle.push(slot.name.as_str());
            return Err(Diagnostic::error(
                "cyclic-reference",
                format!("cyclic reference detected: {}", cycle.join(" -> ")),
            )
            .with_span(access_span));
        }

        let Some(thunk) = &slot.value else {
            return Err(Diagnostic::error(
                "missing-required-field",
                format!("field `{}` has no value", slot.name),
            )
            .with_span(slot.span));
        };

        self.eval_stack.push(key);
        let field_ctx = EvalCtx {
            self_obj: Some(Rc::clone(obj)),
            super_obj: obj.super_obj.clone(),
            super_thunk: match thunk {
                FieldThunk::Ast { super_thunk, .. } => super_thunk.as_deref().cloned(),
                FieldThunk::Val(_) => None,
            },
            file_id: None,
        };
        let result = self.eval_thunk(thunk, &field_ctx, slot.span);
        self.eval_stack.pop();

        let mut val = result?;
        if let RVal::Object(mut child_obj) = val.clone() {
            let schemas: Vec<Rc<SchemaDef>> = obj.fields[idx]
                .constraints
                .iter()
                .filter_map(|c| match c {
                    Constraint::Schema(s) => Some(Rc::clone(s)),
                    _ => None,
                })
                .collect();
            for s in schemas {
                child_obj = self.apply_schema(&s, &child_obj, &field_ctx, obj.fields[idx].span)?;
            }
            val = RVal::Object(child_obj);
        }
        *obj.fields[idx].cache.borrow_mut() = Some(val.clone());
        Ok(val)
    }

    fn eval_thunk(
        &mut self,
        thunk: &FieldThunk,
        ctx: &EvalCtx,
        _span: Span,
    ) -> Result<RVal, Diagnostic> {
        match thunk {
            FieldThunk::Val(v) => Ok(v.clone()),
            FieldThunk::Ast {
                expr,
                env,
                super_thunk,
            } => {
                let next_ctx = EvalCtx {
                    self_obj: ctx.self_obj.clone(),
                    super_obj: ctx.super_obj.clone(),
                    super_thunk: super_thunk
                        .as_deref()
                        .cloned()
                        .or_else(|| ctx.super_thunk.clone()),
                    file_id: ctx.file_id.clone(),
                };
                self.eval_expr(expr, env, &next_ctx)
            }
        }
    }

    fn merge_objects(
        &mut self,
        base: &Rc<ObjectThunk>,
        overlay: &Rc<ObjectThunk>,
        ctx: &EvalCtx,
    ) -> Result<Rc<ObjectThunk>, Diagnostic> {
        let new_id = self.alloc_id();
        let mut merged = base.clone_fresh(new_id);
        merged.super_obj = Some(Rc::clone(base));
        if overlay.closed {
            merged.closed = true;
        }
        if overlay.schema_name.is_some() {
            merged.schema_name = overlay.schema_name.clone();
        }
        if let Some(ak) = &overlay.allowed_keys {
            merged.allowed_keys = Some(ak.clone());
        }
        merged.checks.extend(overlay.checks.clone());
        merged.when_checks.extend(overlay.when_checks.clone());

        for o_slot in &overlay.fields {
            if let Some(idx) = merged.find(&o_slot.name) {
                let b_slot = &mut merged.fields[idx];
                b_slot.constraints.extend(o_slot.constraints.clone());
                b_slot.optional = o_slot.optional && b_slot.optional;

                if o_slot.is_append
                    && let (Some(b_thunk), Some(o_thunk)) = (&b_slot.value, &o_slot.value)
                {
                    let b_ctx = EvalCtx {
                        self_obj: Some(Rc::clone(base)),
                        super_obj: base.super_obj.clone(),
                        super_thunk: None,
                        file_id: ctx.file_id.clone(),
                    };
                    let o_ctx = EvalCtx {
                        self_obj: Some(Rc::clone(overlay)),
                        super_obj: overlay.super_obj.clone(),
                        super_thunk: None,
                        file_id: ctx.file_id.clone(),
                    };
                    let bv = self.eval_thunk(b_thunk, &b_ctx, b_slot.span)?;
                    let ov = self.eval_thunk(o_thunk, &o_ctx, o_slot.span)?;
                    let combined = match (bv, ov) {
                        (RVal::List(mut xs), RVal::List(ys)) => {
                            xs.extend(ys);
                            RVal::List(xs)
                        }
                        (RVal::List(mut xs), item) => {
                            xs.push(item);
                            RVal::List(xs)
                        }
                        (RVal::Object(a), RVal::Object(b)) => {
                            RVal::Object(self.merge_objects(&a, &b, ctx)?)
                        }
                        (l, r) => {
                            return Err(Diagnostic::error(
                                "type-error",
                                format!(
                                    "cannot apply `+=` to {} and {}",
                                    l.type_name(),
                                    r.type_name()
                                ),
                            )
                            .with_span(o_slot.span));
                        }
                    };
                    b_slot.value = Some(FieldThunk::Val(combined));
                    *b_slot.cache.borrow_mut() = None;
                    b_slot.span = o_slot.span;
                    continue;
                }

                let new_val = match (&b_slot.value, &o_slot.value) {
                    (Some(b_thunk), Some(o_thunk)) => {
                        let b_peek = self.try_peek_object(b_thunk, base, ctx);
                        let o_peek = self.try_peek_object(o_thunk, overlay, ctx);
                        if let (Some(b_obj), Some(o_obj)) = (b_peek, o_peek) {
                            let child = self.merge_objects(&b_obj, &o_obj, ctx)?;
                            Some(FieldThunk::Val(RVal::Object(child)))
                        } else {
                            Some(attach_super(o_thunk.clone(), b_thunk.clone()))
                        }
                    }
                    (Some(_), None) => b_slot.value.clone(),
                    (None, Some(o_thunk)) => Some(o_thunk.clone()),
                    (None, None) => None,
                };
                b_slot.value = new_val;
                *b_slot.cache.borrow_mut() = None;
                b_slot.span = o_slot.span;
            } else {
                merged.fields.push(FieldSlot {
                    name: o_slot.name.clone(),
                    optional: o_slot.optional,
                    is_append: false,
                    constraints: o_slot.constraints.clone(),
                    value: o_slot.value.clone(),
                    cache: RefCell::new(None),
                    span: o_slot.span,
                });
            }
        }

        Ok(Rc::new(merged))
    }

    fn try_peek_object(
        &mut self,
        thunk: &FieldThunk,
        owner: &Rc<ObjectThunk>,
        ctx: &EvalCtx,
    ) -> Option<Rc<ObjectThunk>> {
        match thunk {
            FieldThunk::Val(RVal::Object(o)) => Some(Rc::clone(o)),
            FieldThunk::Ast { expr, .. } => {
                let is_likely_obj = matches!(
                    expr.kind,
                    ExprKind::Object(_)
                        | ExprKind::SchemaApply { .. }
                        | ExprKind::AnchorRef(_)
                        | ExprKind::Anchored { .. }
                        | ExprKind::Binary {
                            op: BinaryOp::With | BinaryOp::Unify | BinaryOp::Add,
                            ..
                        }
                );
                if !is_likely_obj {
                    return None;
                }
                let local_ctx = EvalCtx {
                    self_obj: Some(Rc::clone(owner)),
                    super_obj: owner.super_obj.clone(),
                    super_thunk: None,
                    file_id: ctx.file_id.clone(),
                };
                match self.eval_thunk(thunk, &local_ctx, expr.span) {
                    Ok(RVal::Object(o)) => Some(o),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    fn unify_values(
        &mut self,
        lhs: RVal,
        rhs: RVal,
        ctx: &EvalCtx,
        span: Span,
    ) -> Result<RVal, Diagnostic> {
        match (lhs, rhs) {
            (RVal::Constraint(a), RVal::Constraint(b)) => {
                Ok(RVal::Constraint(Constraint::All(vec![a, b])))
            }
            (RVal::Constraint(c), val) | (val, RVal::Constraint(c)) => {
                if let (Constraint::Schema(schema), RVal::Object(obj)) = (&c, &val) {
                    let applied = self.apply_schema(schema, obj, ctx, span)?;
                    return Ok(RVal::Object(applied));
                }
                self.check_constraint(&val, &c, "", span, ctx)?;
                Ok(val)
            }
            (RVal::Object(a), RVal::Object(b)) => {
                let new_id = self.alloc_id();
                let mut out = a.clone_fresh(new_id);
                out.closed = a.closed || b.closed;
                out.checks.extend(b.checks.clone());
                out.when_checks.extend(b.when_checks.clone());
                if out.allowed_keys.is_none() {
                    out.allowed_keys = b.allowed_keys.clone();
                } else if let (Some(ak), Some(bk)) = (&mut out.allowed_keys, &b.allowed_keys) {
                    for k in bk {
                        if !ak.contains(k) {
                            ak.push(k.clone());
                        }
                    }
                }

                for b_slot in &b.fields {
                    if let Some(idx) = out.find(&b_slot.name) {
                        let a_slot = &mut out.fields[idx];
                        a_slot.constraints.extend(b_slot.constraints.clone());
                        a_slot.optional = a_slot.optional && b_slot.optional;
                        match (&a_slot.value, &b_slot.value) {
                            (Some(_), Some(_)) => {
                                let av = self.force_field(&a, &b_slot.name, ctx, span)?;
                                let bv = self.force_field(&b, &b_slot.name, ctx, span)?;
                                let unified = self.unify_values(av, bv, ctx, span)?;
                                a_slot.value = Some(FieldThunk::Val(unified));
                            }
                            (None, Some(v)) => {
                                a_slot.value = Some(v.clone());
                            }
                            _ => {}
                        }
                    } else {
                        out.fields.push(b_slot.clone());
                    }
                }
                Ok(RVal::Object(Rc::new(out)))
            }
            (a, b) => {
                let va = self.manifest_value(&a, "")?;
                let vb = self.manifest_value(&b, "")?;
                if va == vb {
                    Ok(a)
                } else {
                    Err(Diagnostic::error(
                        "unification-conflict",
                        format!(
                            "cannot unify `{}` with `{}`",
                            va.repr_string(),
                            vb.repr_string()
                        ),
                    )
                    .with_span(span))
                }
            }
        }
    }

    pub(crate) fn apply_schema(
        &mut self,
        schema: &Rc<SchemaDef>,
        body: &Rc<ObjectThunk>,
        ctx: &EvalCtx,
        _span: Span,
    ) -> Result<Rc<ObjectThunk>, Diagnostic> {
        let base_id = self.alloc_id();
        let mut base = ObjectThunk::new(base_id);
        base.closed = schema.closed;
        base.schema_name = Some(schema.name.clone());
        base.allowed_keys = Some(schema.fields.iter().map(|f| f.name.clone()).collect());
        base.checks = schema.checks.clone();
        base.when_checks = schema.when_checks.clone();

        for sf in &schema.fields {
            base.fields.push(FieldSlot {
                name: sf.name.clone(),
                optional: sf.optional,
                is_append: false,
                constraints: sf.constraints.clone(),
                value: sf.default.clone(),
                cache: RefCell::new(None),
                span: sf.span,
            });
        }

        let base_rc = Rc::new(base);
        self.merge_objects(&base_rc, body, ctx)
    }

    // ─── Expression Evaluation ───────────────────────────────────────────────

    pub(crate) fn eval_expr(
        &mut self,
        expr: &Expr,
        env: &Rc<EnvFrame>,
        ctx: &EvalCtx,
    ) -> Result<RVal, Diagnostic> {
        self.tick(expr.span)?;
        self.enter_depth(expr.span)?;
        let res = self.eval_expr_inner(expr, env, ctx);
        self.leave_depth();
        res
    }

    fn eval_expr_inner(
        &mut self,
        expr: &Expr,
        env: &Rc<EnvFrame>,
        ctx: &EvalCtx,
    ) -> Result<RVal, Diagnostic> {
        match &expr.kind {
            ExprKind::Null => Ok(RVal::Null),
            ExprKind::Bool(b) => Ok(RVal::Bool(*b)),
            ExprKind::Int(n) => Ok(RVal::Int(*n)),
            ExprKind::Float(f) => Ok(RVal::Float(*f)),
            ExprKind::Duration(d) => Ok(RVal::Duration(*d)),
            ExprKind::Size(s) => Ok(RVal::Size(*s)),
            ExprKind::Timestamp(ts) => {
                if !validate_timestamp(ts) {
                    return Err(Diagnostic::error(
                        "invalid-timestamp",
                        format!("invalid ISO-8601 timestamp `{ts}`"),
                    )
                    .with_span(expr.span));
                }
                Ok(RVal::Timestamp(ts.clone()))
            }
            ExprKind::Bytes(b) => Ok(RVal::Bytes(b.clone())),
            ExprKind::String(s) => Ok(RVal::String(s.clone())),
            ExprKind::Interpolated(segs) => Ok(RVal::String(
                self.eval_interpolated(segs, env, ctx, expr.span)?,
            )),
            ExprKind::Ident(name) => {
                if let Some(local) = env.get_local(name) {
                    return Ok(local);
                }
                if let Some(sobj) = &ctx.self_obj
                    && sobj.find(name).is_some()
                {
                    return self.force_field(sobj, name, ctx, expr.span);
                }
                env.get_global(name).ok_or_else(|| {
                    Diagnostic::error(
                        "undefined-variable",
                        format!("undefined identifier `{name}`"),
                    )
                    .with_span(expr.span)
                })
            }
            ExprKind::Placeholder => env.get("_").ok_or_else(|| {
                Diagnostic::error(
                    "undefined-variable",
                    "`_` placeholder can only be used inside a `where` predicate",
                )
                .with_span(expr.span)
            }),
            ExprKind::SelfRef => ctx.self_obj.clone().map(RVal::Object).ok_or_else(|| {
                Diagnostic::error(
                    "undefined-variable",
                    "`self` is only valid inside an object or schema check",
                )
                .with_span(expr.span)
            }),
            ExprKind::SuperRef => {
                if let Some(thunk) = &ctx.super_thunk {
                    self.eval_thunk(thunk, ctx, expr.span)
                } else if let Some(obj) = &ctx.super_obj {
                    Ok(RVal::Object(Rc::clone(obj)))
                } else {
                    Err(Diagnostic::error(
                        "undefined-variable",
                        "`super` is only valid when overriding a field or object",
                    )
                    .with_span(expr.span))
                }
            }
            ExprKind::AnchorRef(name) => {
                env.get(&format!("{ANCHOR_PREFIX}{name}")).ok_or_else(|| {
                    Diagnostic::error("undefined-variable", format!("undefined anchor `*{name}`"))
                        .with_span(expr.span)
                })
            }
            ExprKind::Anchored { name, value } => {
                let val = self.eval_expr(value, env, ctx)?;
                env.insert(format!("{ANCHOR_PREFIX}{name}"), val.clone());
                Ok(val)
            }
            ExprKind::List(items) => {
                let mut out = Vec::new();
                self.eval_list_items(items, env, ctx, &mut out)?;
                Ok(RVal::List(out))
            }
            ExprKind::Object(entries) => {
                let obj = self.build_object(entries, env, ctx)?;
                Ok(RVal::Object(obj))
            }
            ExprKind::ListType { elem } => {
                let c = self.eval_as_constraint(elem, env, ctx)?;
                Ok(RVal::Constraint(Constraint::List {
                    elem: Box::new(c),
                    preds: Vec::new(),
                }))
            }
            ExprKind::MapType { key, val } => {
                let kc = self.eval_as_constraint(key, env, ctx)?;
                let vc = self.eval_as_constraint(val, env, ctx)?;
                Ok(RVal::Constraint(Constraint::Map {
                    key: Box::new(kc),
                    val: Box::new(vc),
                }))
            }
            ExprKind::Tabular { schema, rows } => {
                let s_val = self.eval_expr(schema, env, ctx)?;
                let Constraint::Schema(s_def) = self.rval_to_constraint(s_val, schema.span)? else {
                    return Err(Diagnostic::error(
                        "type-error",
                        "tabular `@Type[...]` requires a `@type` or `schema`",
                    )
                    .with_span(schema.span));
                };
                let mut out = Vec::with_capacity(rows.len());
                for (r_idx, row) in rows.iter().enumerate() {
                    if row.len() > s_def.fields.len() {
                        return Err(Diagnostic::error(
                            "constraint-violation",
                            format!(
                                "@{} row {} has {} columns, expected at most {}",
                                s_def.name,
                                r_idx + 1,
                                row.len(),
                                s_def.fields.len()
                            ),
                        )
                        .with_span(expr.span));
                    }
                    let row_id = self.alloc_id();
                    let mut row_obj = ObjectThunk::new(row_id);
                    for (c_idx, cell_expr) in row.iter().enumerate() {
                        let col_def = &s_def.fields[c_idx];
                        let cell_val = self.eval_expr(cell_expr, env, ctx)?;
                        row_obj.fields.push(FieldSlot {
                            name: col_def.name.clone(),
                            optional: false,
                            is_append: false,
                            constraints: Vec::new(),
                            value: Some(FieldThunk::Val(cell_val)),
                            cache: RefCell::new(None),
                            span: cell_expr.span,
                        });
                    }
                    let applied = self.apply_schema(&s_def, &Rc::new(row_obj), ctx, expr.span)?;
                    self.validate_object(&applied, &format!("{}[{r_idx}]", s_def.name), ctx)?;
                    out.push(RVal::Object(applied));
                }
                Ok(RVal::List(out))
            }
            ExprKind::FieldAccess {
                target,
                field,
                optional,
            } => {
                if matches!(target.kind, ExprKind::SuperRef)
                    && let Some(sobj) = &ctx.super_obj
                {
                    if *optional && sobj.find(field).is_none() {
                        return Ok(RVal::Null);
                    }
                    return self.force_field(sobj, field, ctx, expr.span);
                }

                let tval = self.eval_expr(target, env, ctx)?;
                if *optional && matches!(tval, RVal::Null) {
                    return Ok(RVal::Null);
                }
                self.eval_property_or_field(&tval, field, *optional, ctx, expr.span)
            }
            ExprKind::Index { target, index } => {
                let tval = self.eval_expr(target, env, ctx)?;
                let ival = self.eval_expr(index, env, ctx)?;
                match (tval, ival) {
                    (RVal::List(xs), RVal::Int(i)) => {
                        let len = xs.len() as i64;
                        let actual = if i < 0 { len + i } else { i };
                        if actual < 0 || actual >= len {
                            return Err(Diagnostic::error(
                                "runtime-error",
                                format!("list index {i} out of bounds (len {len})"),
                            )
                            .with_span(expr.span));
                        }
                        Ok(xs[actual as usize].clone())
                    }
                    (RVal::Object(obj), RVal::String(k)) => {
                        self.force_field(&obj, &k, ctx, expr.span)
                    }
                    (t, i) => Err(Diagnostic::error(
                        "type-error",
                        format!("cannot index {} with {}", t.type_name(), i.type_name()),
                    )
                    .with_span(expr.span)),
                }
            }
            ExprKind::GenericType { name, args } => {
                self.eval_generic_type(name, args, env, ctx, expr.span)
            }
            ExprKind::SchemaApply { schema, entries } => {
                let s_val = self.eval_expr(schema, env, ctx)?;
                let c = self.rval_to_constraint(s_val, schema.span)?;
                let Constraint::Schema(s_def) = c else {
                    return Err(Diagnostic::error(
                        "type-error",
                        "expected a schema before `{ ... }`",
                    )
                    .with_span(schema.span));
                };
                let body = self.build_object(entries, env, ctx)?;
                let applied = self.apply_schema(&s_def, &body, ctx, expr.span)?;
                Ok(RVal::Object(applied))
            }
            ExprKind::Call { callee, args } => self.eval_call(callee, args, env, ctx, expr.span),
            ExprKind::Unary { op, expr: inner } => {
                let val = self.eval_expr(inner, env, ctx)?;
                match op {
                    UnaryOp::Neg => match val {
                        RVal::Int(n) => n.checked_neg().map(RVal::Int).ok_or_else(|| {
                            Diagnostic::error("runtime-error", "integer negation overflow")
                                .with_span(expr.span)
                        }),
                        RVal::Float(f) => Ok(RVal::Float(-f)),
                        RVal::Duration(d) => d.checked_neg().map(RVal::Duration).ok_or_else(|| {
                            Diagnostic::error("runtime-error", "duration negation overflow")
                                .with_span(expr.span)
                        }),
                        other => Err(Diagnostic::error(
                            "type-error",
                            format!("cannot negate {}", other.type_name()),
                        )
                        .with_span(expr.span)),
                    },
                    UnaryOp::Not => match val {
                        RVal::Bool(b) => Ok(RVal::Bool(!b)),
                        other => Err(Diagnostic::error(
                            "type-error",
                            format!(
                                "operator `!`/`not` requires bool, got {}",
                                other.type_name()
                            ),
                        )
                        .with_span(expr.span)),
                    },
                    UnaryOp::Nullable => {
                        let c = self.rval_to_constraint(val, inner.span)?;
                        Ok(RVal::Constraint(Constraint::Union(vec![
                            c,
                            Constraint::Null,
                        ])))
                    }
                }
            }
            ExprKind::Binary { op, lhs, rhs } => {
                self.eval_binary(*op, lhs, rhs, env, ctx, expr.span)
            }
            ExprKind::Where { base, pred } => {
                let bval = self.eval_expr(base, env, ctx)?;
                match bval {
                    RVal::List(xs) => {
                        let mut kept = Vec::new();
                        for item in xs {
                            let child_env = EnvFrame::new(Some(Rc::clone(env)));
                            child_env.insert("_", item.clone());
                            let ok = self.eval_expr(pred, &child_env, ctx)?;
                            let RVal::Bool(b) = ok else {
                                return Err(Diagnostic::error(
                                    "type-error",
                                    format!(
                                        "`where` predicate must return bool, got {}",
                                        ok.type_name()
                                    ),
                                )
                                .with_span(pred.span));
                            };
                            if b {
                                kept.push(item);
                            }
                        }
                        Ok(RVal::List(kept))
                    }
                    other => {
                        let c = self.rval_to_constraint(other, base.span)?;
                        Ok(RVal::Constraint(Constraint::Where {
                            base: Box::new(c),
                            pred: pred.as_ref().clone(),
                            env: Rc::clone(env),
                        }))
                    }
                }
            }
            ExprKind::If {
                cond,
                then_branch,
                else_branch,
            } => {
                let cval = self.eval_expr(cond, env, ctx)?;
                let RVal::Bool(b) = cval else {
                    return Err(Diagnostic::error(
                        "type-error",
                        format!("`if` condition must be bool, got {}", cval.type_name()),
                    )
                    .with_span(cond.span));
                };
                if b {
                    self.eval_expr(then_branch, env, ctx)
                } else {
                    self.eval_expr(else_branch, env, ctx)
                }
            }
            ExprKind::Lambda { params, body } => Ok(RVal::Func(FuncVal::Lambda {
                params: params.clone(),
                ret: None,
                body: body.as_ref().clone(),
                env: Rc::clone(env),
            })),
        }
    }

    fn eval_list_items(
        &mut self,
        items: &[ListItem],
        env: &Rc<EnvFrame>,
        ctx: &EvalCtx,
        out: &mut Vec<RVal>,
    ) -> Result<(), Diagnostic> {
        for item in items {
            match item {
                ListItem::Expr(e) => {
                    out.push(self.eval_expr(e, env, ctx)?);
                }
                ListItem::Spread(e, span) => {
                    let val = self.eval_expr(e, env, ctx)?;
                    let RVal::List(xs) = val else {
                        return Err(Diagnostic::error(
                            "type-error",
                            format!("list spread `...` requires list, got {}", val.type_name()),
                        )
                        .with_span(*span));
                    };
                    out.extend(xs);
                }
                ListItem::If {
                    cond,
                    then_items,
                    else_items,
                    ..
                } => {
                    let cval = self.eval_expr(cond, env, ctx)?;
                    let RVal::Bool(b) = cval else {
                        return Err(Diagnostic::error(
                            "type-error",
                            format!("`if` condition must be bool, got {}", cval.type_name()),
                        )
                        .with_span(cond.span));
                    };
                    if b {
                        self.eval_list_items(then_items, env, ctx, out)?;
                    } else if let Some(els) = else_items {
                        self.eval_list_items(els, env, ctx, out)?;
                    }
                }
                ListItem::For {
                    key_var,
                    val_var,
                    iter,
                    filter,
                    body,
                    ..
                } => {
                    let items = self.eval_iterable(iter, env, ctx)?;
                    for (k_opt, v) in items {
                        let loop_env = EnvFrame::new(Some(Rc::clone(env)));
                        if let Some(kname) = key_var {
                            loop_env.insert(kname.clone(), k_opt.unwrap_or(RVal::Null));
                        }
                        loop_env.insert(val_var.clone(), v);
                        if let Some(f_expr) = filter {
                            let fval = self.eval_expr(f_expr, &loop_env, ctx)?;
                            let RVal::Bool(keep) = fval else {
                                return Err(Diagnostic::error(
                                    "type-error",
                                    format!(
                                        "`for ... if` filter must be bool, got {}",
                                        fval.type_name()
                                    ),
                                )
                                .with_span(f_expr.span));
                            };
                            if !keep {
                                continue;
                            }
                        }
                        out.push(self.eval_expr(body, &loop_env, ctx)?);
                    }
                }
            }
        }
        Ok(())
    }

    fn eval_iterable(
        &mut self,
        iter: &Expr,
        env: &Rc<EnvFrame>,
        ctx: &EvalCtx,
    ) -> Result<Vec<(Option<RVal>, RVal)>, Diagnostic> {
        let val = self.eval_expr(iter, env, ctx)?;
        match val {
            RVal::List(xs) => Ok(xs
                .into_iter()
                .enumerate()
                .map(|(i, x)| (Some(RVal::Int(i as i64)), x))
                .collect()),
            RVal::Object(obj) => {
                let mut pairs = Vec::with_capacity(obj.fields.len());
                for i in 0..obj.fields.len() {
                    let name = obj.fields[i].name.clone();
                    let v = self.force_slot(&obj, i, ctx, iter.span)?;
                    pairs.push((Some(RVal::String(name)), v));
                }
                Ok(pairs)
            }
            RVal::Range {
                start,
                end,
                inclusive,
            } => match (*start, *end) {
                (RVal::Int(a), RVal::Int(b)) => {
                    let mut out = Vec::new();
                    let count = if inclusive { b - a + 1 } else { b - a };
                    if count > 100_000 {
                        return Err(Diagnostic::error(
                            "budget-exceeded",
                            "range iteration exceeds 100,000 elements",
                        )
                        .with_span(iter.span));
                    }
                    let mut cur = a;
                    while if inclusive { cur <= b } else { cur < b } {
                        out.push((None, RVal::Int(cur)));
                        cur += 1;
                    }
                    Ok(out)
                }
                _ => Err(
                    Diagnostic::error("type-error", "only integer ranges can be iterated")
                        .with_span(iter.span),
                ),
            },
            other => Err(Diagnostic::error(
                "type-error",
                format!("cannot iterate over {}", other.type_name()),
            )
            .with_span(iter.span)),
        }
    }

    fn eval_property_or_field(
        &mut self,
        target: &RVal,
        field: &str,
        optional: bool,
        ctx: &EvalCtx,
        span: Span,
    ) -> Result<RVal, Diagnostic> {
        match target {
            RVal::Object(obj) => {
                if optional && obj.find(field).is_none() {
                    return Ok(RVal::Null);
                }
                self.force_field(obj, field, ctx, span)
            }
            RVal::Duration(ns) => {
                let val = match field {
                    "ns" => RVal::Int(*ns),
                    "us" => RVal::Float(*ns as f64 / 1_000.0),
                    "ms" => RVal::Float(*ns as f64 / 1_000_000.0),
                    "s" => RVal::Float(*ns as f64 / 1_000_000_000.0),
                    "m" => RVal::Float(*ns as f64 / 60_000_000_000.0),
                    "h" => RVal::Float(*ns as f64 / 3_600_000_000_000.0),
                    "d" => RVal::Float(*ns as f64 / 86_400_000_000_000.0),
                    _ => {
                        return Err(Diagnostic::error(
                            "undefined-field",
                            format!("unknown duration property `.{field}`"),
                        )
                        .with_span(span));
                    }
                };
                Ok(val)
            }
            RVal::Size(bytes) => {
                let val = match field {
                    "bytes" => RVal::Int(*bytes as i64),
                    "kb" => RVal::Float(*bytes as f64 / 1_000.0),
                    "mb" => RVal::Float(*bytes as f64 / 1_000_000.0),
                    "gb" => RVal::Float(*bytes as f64 / 1_000_000_000.0),
                    "tb" => RVal::Float(*bytes as f64 / 1_000_000_000_000.0),
                    "kib" => RVal::Float(*bytes as f64 / 1024.0),
                    "mib" => RVal::Float(*bytes as f64 / 1_048_576.0),
                    "gib" => RVal::Float(*bytes as f64 / 1_073_741_824.0),
                    "tib" => RVal::Float(*bytes as f64 / 1_099_511_627_776.0),
                    _ => {
                        return Err(Diagnostic::error(
                            "undefined-field",
                            format!("unknown size property `.{field}`"),
                        )
                        .with_span(span));
                    }
                };
                Ok(val)
            }
            RVal::Bytes(b) => match field {
                "len" => Ok(RVal::Int(b.len() as i64)),
                "is_empty" => Ok(RVal::Bool(b.is_empty())),
                "base64" => Ok(RVal::String(encode_base64(b))),
                _ => Err(Diagnostic::error(
                    "undefined-field",
                    format!("unknown bytes property `.{field}`"),
                )
                .with_span(span)),
            },
            RVal::String(s) => match field {
                "len" => Ok(RVal::Int(s.chars().count() as i64)),
                "is_empty" => Ok(RVal::Bool(s.is_empty())),
                _ => Err(Diagnostic::error(
                    "undefined-field",
                    format!("unknown text property `.{field}`"),
                )
                .with_span(span)),
            },
            RVal::List(xs) => match field {
                "len" => Ok(RVal::Int(xs.len() as i64)),
                "is_empty" => Ok(RVal::Bool(xs.is_empty())),
                _ => Err(Diagnostic::error(
                    "undefined-field",
                    format!("unknown list property `.{field}`"),
                )
                .with_span(span)),
            },
            other => Err(Diagnostic::error(
                "type-error",
                format!("cannot access field `.{field}` on {}", other.type_name()),
            )
            .with_span(span)),
        }
    }

    fn eval_generic_type(
        &mut self,
        name: &str,
        args: &[Expr],
        env: &Rc<EnvFrame>,
        ctx: &EvalCtx,
        span: Span,
    ) -> Result<RVal, Diagnostic> {
        match name {
            "List" => {
                if args.len() != 1 {
                    return Err(Diagnostic::error(
                        "type-error",
                        format!("`List<T>` expects 1 type argument, got {}", args.len()),
                    )
                    .with_span(span));
                }
                let elem = self.eval_as_constraint(&args[0], env, ctx)?;
                Ok(RVal::Constraint(Constraint::List {
                    elem: Box::new(elem),
                    preds: Vec::new(),
                }))
            }
            "Map" => {
                if args.len() != 2 {
                    return Err(Diagnostic::error(
                        "type-error",
                        format!("`Map<K, V>` expects 2 type arguments, got {}", args.len()),
                    )
                    .with_span(span));
                }
                let key = self.eval_as_constraint(&args[0], env, ctx)?;
                let val = self.eval_as_constraint(&args[1], env, ctx)?;
                Ok(RVal::Constraint(Constraint::Map {
                    key: Box::new(key),
                    val: Box::new(val),
                }))
            }
            _ => Err(Diagnostic::error(
                "type-error",
                format!("`{name}` does not accept generic type arguments"),
            )
            .with_span(span)),
        }
    }

    fn eval_call(
        &mut self,
        callee: &Expr,
        args: &[CallArg],
        env: &Rc<EnvFrame>,
        ctx: &EvalCtx,
        span: Span,
    ) -> Result<RVal, Diagnostic> {
        let callee_val = match &callee.kind {
            ExprKind::Ident(name) => {
                if let Some(local) = env.get_local(name) {
                    local
                } else if let Some(sobj) = &ctx.self_obj
                    && sobj.find(name).is_some()
                {
                    let candidate = self.force_field(sobj, name, ctx, callee.span)?;
                    if matches!(candidate, RVal::Func(_) | RVal::Constraint(_)) {
                        candidate
                    } else if let Some(global) = env.get_global(name) {
                        global
                    } else {
                        candidate
                    }
                } else {
                    env.get_global(name).ok_or_else(|| {
                        Diagnostic::error(
                            "undefined-variable",
                            format!("undefined identifier `{name}`"),
                        )
                        .with_span(callee.span)
                    })?
                }
            }
            _ => self.eval_expr(callee, env, ctx)?,
        };

        match callee_val {
            RVal::Constraint(Constraint::Any) if args.len() == 2 => {
                let mut eval_args = Vec::with_capacity(2);
                for a in args {
                    match a {
                        CallArg::Expr(e) => eval_args.push(self.eval_expr(e, env, ctx)?),
                        CallArg::Pred(_, pspan) => {
                            return Err(Diagnostic::error(
                                "unexpected-token",
                                "constraint predicate shorthand cannot be passed to `any()`",
                            )
                            .with_span(*pspan));
                        }
                    }
                }
                stdlib::call_builtin(self, "any", eval_args, ctx, span)
            }
            RVal::Constraint(base_c) => self.eval_constraint_call(base_c, args, env, ctx, span),
            RVal::Func(func) => {
                let mut eval_args = Vec::with_capacity(args.len());
                for a in args {
                    match a {
                        CallArg::Expr(e) => eval_args.push(self.eval_expr(e, env, ctx)?),
                        CallArg::Pred(_, pspan) => {
                            return Err(Diagnostic::error(
                                "unexpected-token",
                                "constraint predicate shorthand can only be passed to a type constraint",
                            )
                            .with_span(*pspan));
                        }
                    }
                }
                self.invoke_func(&func, eval_args, ctx, span)
            }
            other => Err(Diagnostic::error(
                "type-error",
                format!("cannot call value of type {}", other.type_name()),
            )
            .with_span(span)),
        }
    }

    fn eval_constraint_call(
        &mut self,
        base: Constraint,
        args: &[CallArg],
        env: &Rc<EnvFrame>,
        ctx: &EvalCtx,
        _span: Span,
    ) -> Result<RVal, Diagnostic> {
        let mut preds = Vec::new();
        let mut ranges = Vec::new();
        for a in args {
            match a {
                CallArg::Pred(p, pspan) => {
                    preds.push(self.eval_pred_ast(p, env, ctx, *pspan)?);
                }
                CallArg::Expr(e) => {
                    let val = self.eval_expr(e, env, ctx)?;
                    match val {
                        RVal::Range {
                            start,
                            end,
                            inclusive,
                        } => {
                            ranges.push(Constraint::Range {
                                start,
                                end,
                                inclusive,
                            });
                        }
                        RVal::Constraint(c) => ranges.push(c),
                        other => ranges.push(self.rval_to_constraint(other, e.span)?),
                    }
                }
            }
        }

        if let Constraint::List {
            elem,
            preds: mut existing,
        } = base
        {
            existing.extend(preds);
            let mut all = vec![Constraint::List {
                elem,
                preds: existing,
            }];
            all.extend(ranges);
            return Ok(RVal::Constraint(if all.len() == 1 {
                all.pop().unwrap()
            } else {
                Constraint::All(all)
            }));
        }

        let mut all = vec![base];
        all.extend(ranges);
        for p in preds {
            all.push(Constraint::Pred(p));
        }
        if all.len() > 1 {
            Ok(RVal::Constraint(Constraint::All(all)))
        } else {
            Ok(RVal::Constraint(all.pop().unwrap()))
        }
    }

    fn eval_pred_ast(
        &mut self,
        pred: &PredAst,
        env: &Rc<EnvFrame>,
        ctx: &EvalCtx,
        _span: Span,
    ) -> Result<ConstraintPred, Diagnostic> {
        match pred {
            PredAst::Compare(op, rhs) => {
                let val = self.eval_expr(rhs, env, ctx)?;
                Ok(ConstraintPred::Compare(*op, Box::new(val)))
            }
            PredAst::Len(op, rhs) => {
                let val = self.eval_expr(rhs, env, ctx)?;
                let RVal::Int(n) = val else {
                    return Err(Diagnostic::error(
                        "type-error",
                        format!(
                            "`len` constraint bound must be int, got {}",
                            val.type_name()
                        ),
                    )
                    .with_span(rhs.span));
                };
                if n < 0 {
                    return Err(Diagnostic::error(
                        "constraint-violation",
                        "`len` constraint bound cannot be negative",
                    )
                    .with_span(rhs.span));
                }
                Ok(ConstraintPred::Len(*op, n as usize))
            }
            PredAst::Matches(pat_expr) => {
                let val = self.eval_expr(pat_expr, env, ctx)?;
                let RVal::String(pat) = val else {
                    return Err(Diagnostic::error(
                        "type-error",
                        format!("`match` pattern must be text, got {}", val.type_name()),
                    )
                    .with_span(pat_expr.span));
                };
                let regex = Regex::compile(&pat).map_err(|e| {
                    Diagnostic::error(
                        "constraint-violation",
                        format!("invalid regex `{pat}`: {e}"),
                    )
                    .with_span(pat_expr.span)
                })?;
                Ok(ConstraintPred::Matches {
                    pattern: pat,
                    regex,
                })
            }
            PredAst::StartsWith(e) => {
                let RVal::String(s) = self.eval_expr(e, env, ctx)? else {
                    return Err(Diagnostic::error(
                        "type-error",
                        "`starts_with` argument must be text",
                    )
                    .with_span(e.span));
                };
                Ok(ConstraintPred::StartsWith(s))
            }
            PredAst::EndsWith(e) => {
                let RVal::String(s) = self.eval_expr(e, env, ctx)? else {
                    return Err(Diagnostic::error(
                        "type-error",
                        "`ends_with` argument must be text",
                    )
                    .with_span(e.span));
                };
                Ok(ConstraintPred::EndsWith(s))
            }
            PredAst::Contains(e) => {
                let v = self.eval_expr(e, env, ctx)?;
                Ok(ConstraintPred::Contains(Box::new(v)))
            }
            PredAst::Unique => Ok(ConstraintPred::Unique),
        }
    }

    pub(crate) fn invoke_func(
        &mut self,
        func: &FuncVal,
        args: Vec<RVal>,
        ctx: &EvalCtx,
        span: Span,
    ) -> Result<RVal, Diagnostic> {
        match func {
            FuncVal::Builtin(name) => stdlib::call_builtin(self, name, args, ctx, span),
            FuncVal::Lambda {
                params,
                ret,
                body,
                env,
            } => {
                if args.len() > params.len() {
                    return Err(Diagnostic::error(
                        "type-error",
                        format!(
                            "function expects at most {} argument(s), got {}",
                            params.len(),
                            args.len()
                        ),
                    )
                    .with_span(span));
                }
                let call_env = EnvFrame::new(Some(Rc::clone(env)));
                for (i, p) in params.iter().enumerate() {
                    let arg_val = if let Some(val) = args.get(i) {
                        val.clone()
                    } else if let Some(def_expr) = &p.default {
                        self.eval_expr(def_expr, &call_env, ctx)?
                    } else {
                        return Err(Diagnostic::error(
                            "type-error",
                            format!("missing required argument `{}`", p.name),
                        )
                        .with_span(span));
                    };
                    if let Some(c_expr) = &p.constraint {
                        let c = self.eval_as_constraint(c_expr, env, ctx)?;
                        self.check_constraint(&arg_val, &c, &p.name, span, ctx)?;
                    }
                    call_env.insert(p.name.clone(), arg_val);
                }
                let result = self.eval_expr(body, &call_env, ctx)?;
                if let Some(ret_expr) = ret {
                    let c = self.eval_as_constraint(ret_expr, env, ctx)?;
                    self.check_constraint(&result, &c, "<return>", span, ctx)?;
                }
                Ok(result)
            }
        }
    }

    fn eval_binary(
        &mut self,
        op: BinaryOp,
        lhs: &Expr,
        rhs: &Expr,
        env: &Rc<EnvFrame>,
        ctx: &EvalCtx,
        span: Span,
    ) -> Result<RVal, Diagnostic> {
        match op {
            BinaryOp::And => {
                let lv = self.eval_expr(lhs, env, ctx)?;
                let RVal::Bool(lb) = lv else {
                    return Err(Diagnostic::error(
                        "type-error",
                        format!("operator `and`/`&&` requires bool, got {}", lv.type_name()),
                    )
                    .with_span(lhs.span));
                };
                if !lb {
                    return Ok(RVal::Bool(false));
                }
                let rv = self.eval_expr(rhs, env, ctx)?;
                let RVal::Bool(rb) = rv else {
                    return Err(Diagnostic::error(
                        "type-error",
                        format!("operator `and`/`&&` requires bool, got {}", rv.type_name()),
                    )
                    .with_span(rhs.span));
                };
                Ok(RVal::Bool(rb))
            }
            BinaryOp::Or => {
                let lv = self.eval_expr(lhs, env, ctx)?;
                let RVal::Bool(lb) = lv else {
                    return Err(Diagnostic::error(
                        "type-error",
                        format!("operator `or`/`||` requires bool, got {}", lv.type_name()),
                    )
                    .with_span(lhs.span));
                };
                if lb {
                    return Ok(RVal::Bool(true));
                }
                let rv = self.eval_expr(rhs, env, ctx)?;
                let RVal::Bool(rb) = rv else {
                    return Err(Diagnostic::error(
                        "type-error",
                        format!("operator `or`/`||` requires bool, got {}", rv.type_name()),
                    )
                    .with_span(rhs.span));
                };
                Ok(RVal::Bool(rb))
            }
            BinaryOp::Coalesce => {
                let lv = self.eval_expr(lhs, env, ctx)?;
                if matches!(lv, RVal::Null) {
                    self.eval_expr(rhs, env, ctx)
                } else {
                    Ok(lv)
                }
            }
            BinaryOp::Pipe => self.eval_pipe(lhs, rhs, env, ctx, span),
            BinaryOp::Union => {
                let lv = self.eval_expr(lhs, env, ctx)?;
                let rv = self.eval_expr(rhs, env, ctx)?;
                let lc = self.rval_to_constraint(lv, lhs.span)?;
                let rc = self.rval_to_constraint(rv, rhs.span)?;
                let mut items = Vec::new();
                for c in [lc, rc] {
                    match c {
                        Constraint::Union(inner) => items.extend(inner),
                        other => items.push(other),
                    }
                }
                Ok(RVal::Constraint(Constraint::Union(items)))
            }
            BinaryOp::Unify => {
                let lv = self.eval_expr(lhs, env, ctx)?;
                let rv = self.eval_expr(rhs, env, ctx)?;
                self.unify_values(lv, rv, ctx, span)
            }
            BinaryOp::With => {
                let lv = self.eval_expr(lhs, env, ctx)?;
                let rv = self.eval_expr(rhs, env, ctx)?;
                let base_obj = match lv {
                    RVal::Object(o) => o,
                    RVal::Constraint(Constraint::Schema(s)) => {
                        let empty = Rc::new(ObjectThunk::new(self.alloc_id()));
                        self.apply_schema(&s, &empty, ctx, span)?
                    }
                    other => {
                        return Err(Diagnostic::error(
                            "type-error",
                            format!(
                                "left side of `with` must be object or schema, got {}",
                                other.type_name()
                            ),
                        )
                        .with_span(lhs.span));
                    }
                };
                let RVal::Object(over_obj) = rv else {
                    return Err(Diagnostic::error(
                        "type-error",
                        format!(
                            "right side of `with` must be object, got {}",
                            rv.type_name()
                        ),
                    )
                    .with_span(rhs.span));
                };
                Ok(RVal::Object(self.merge_objects(&base_obj, &over_obj, ctx)?))
            }
            BinaryOp::RangeExcl | BinaryOp::RangeIncl => {
                let lv = self.eval_expr(lhs, env, ctx)?;
                let rv = self.eval_expr(rhs, env, ctx)?;
                Ok(RVal::Range {
                    start: Box::new(lv),
                    end: Box::new(rv),
                    inclusive: op == BinaryOp::RangeIncl,
                })
            }
            BinaryOp::Add => {
                let lv = self.eval_expr(lhs, env, ctx)?;
                let rv = self.eval_expr(rhs, env, ctx)?;
                match (lv, rv) {
                    (RVal::Object(a), RVal::Object(b)) => {
                        Ok(RVal::Object(self.merge_objects(&a, &b, ctx)?))
                    }
                    (l, r) => self.eval_add(l, r, span),
                }
            }
            BinaryOp::Sub => {
                let lv = self.eval_expr(lhs, env, ctx)?;
                let rv = self.eval_expr(rhs, env, ctx)?;
                self.eval_sub(lv, rv, span)
            }
            BinaryOp::Mul => {
                let lv = self.eval_expr(lhs, env, ctx)?;
                let rv = self.eval_expr(rhs, env, ctx)?;
                self.eval_mul(lv, rv, span)
            }
            BinaryOp::Div => {
                let lv = self.eval_expr(lhs, env, ctx)?;
                let rv = self.eval_expr(rhs, env, ctx)?;
                self.eval_div(lv, rv, span)
            }
            BinaryOp::Mod => {
                let lv = self.eval_expr(lhs, env, ctx)?;
                let rv = self.eval_expr(rhs, env, ctx)?;
                match (lv, rv) {
                    (RVal::Int(a), RVal::Int(b)) => {
                        if b == 0 {
                            return Err(Diagnostic::error("runtime-error", "modulo by zero")
                                .with_span(span));
                        }
                        Ok(RVal::Int(a % b))
                    }
                    (l, r) => Err(Diagnostic::error(
                        "type-error",
                        format!(
                            "operator `%` unsupported for {} and {}",
                            l.type_name(),
                            r.type_name()
                        ),
                    )
                    .with_span(span)),
                }
            }
            BinaryOp::Eq | BinaryOp::Ne => {
                let lv = self.eval_expr(lhs, env, ctx)?;
                let rv = self.eval_expr(rhs, env, ctx)?;
                let eq = self.rval_equal(&lv, &rv)?;
                Ok(RVal::Bool(if op == BinaryOp::Eq { eq } else { !eq }))
            }
            BinaryOp::Lt | BinaryOp::Le | BinaryOp::Gt | BinaryOp::Ge => {
                let lv = self.eval_expr(lhs, env, ctx)?;
                let rv = self.eval_expr(rhs, env, ctx)?;
                let cmp_op = match op {
                    BinaryOp::Lt => CmpOp::Lt,
                    BinaryOp::Le => CmpOp::Le,
                    BinaryOp::Gt => CmpOp::Gt,
                    _ => CmpOp::Ge,
                };
                Ok(RVal::Bool(self.compare_rvals(&lv, &rv, cmp_op, span)?))
            }
        }
    }

    fn eval_pipe(
        &mut self,
        lhs: &Expr,
        rhs: &Expr,
        env: &Rc<EnvFrame>,
        ctx: &EvalCtx,
        span: Span,
    ) -> Result<RVal, Diagnostic> {
        let input = self.eval_expr(lhs, env, ctx)?;
        match &rhs.kind {
            ExprKind::Call { callee, args } => {
                let func_val = self.eval_expr(callee, env, ctx)?;
                let func = match func_val {
                    RVal::Func(f) => f,
                    RVal::Constraint(Constraint::Any) => FuncVal::Builtin("any"),
                    other => {
                        return Err(Diagnostic::error(
                            "type-error",
                            format!("pipe target must be function, got {}", other.type_name()),
                        )
                        .with_span(rhs.span));
                    }
                };
                let mut call_args = Vec::with_capacity(args.len() + 1);
                call_args.push(input);
                for a in args {
                    match a {
                        CallArg::Expr(e) => call_args.push(self.eval_expr(e, env, ctx)?),
                        CallArg::Pred(_, ps) => {
                            return Err(Diagnostic::error(
                                "unexpected-token",
                                "constraint predicate cannot be used in pipe call",
                            )
                            .with_span(*ps));
                        }
                    }
                }
                self.invoke_func(&func, call_args, ctx, span)
            }
            _ => {
                let func_val = self.eval_expr(rhs, env, ctx)?;
                let RVal::Func(func) = func_val else {
                    return Err(Diagnostic::error(
                        "type-error",
                        format!("pipe target must be function, got {}", func_val.type_name()),
                    )
                    .with_span(rhs.span));
                };
                self.invoke_func(&func, vec![input], ctx, span)
            }
        }
    }

    fn eval_add(&self, lhs: RVal, rhs: RVal, span: Span) -> Result<RVal, Diagnostic> {
        match (lhs, rhs) {
            (RVal::Int(a), RVal::Int(b)) => a.checked_add(b).map(RVal::Int).ok_or_else(|| {
                Diagnostic::error("runtime-error", "integer overflow").with_span(span)
            }),
            (RVal::Float(a), RVal::Float(b)) => Ok(RVal::Float(a + b)),
            (RVal::Int(a), RVal::Float(b)) => Ok(RVal::Float(a as f64 + b)),
            (RVal::Float(a), RVal::Int(b)) => Ok(RVal::Float(a + b as f64)),
            (RVal::Duration(a), RVal::Duration(b)) => {
                a.checked_add(b).map(RVal::Duration).ok_or_else(|| {
                    Diagnostic::error("runtime-error", "duration overflow").with_span(span)
                })
            }
            (RVal::Size(a), RVal::Size(b)) => a
                .checked_add(b)
                .map(RVal::Size)
                .ok_or_else(|| Diagnostic::error("runtime-error", "size overflow").with_span(span)),
            (RVal::String(a), RVal::String(b)) => Ok(RVal::String(format!("{a}{b}"))),
            (RVal::List(mut a), RVal::List(b)) => {
                a.extend(b);
                Ok(RVal::List(a))
            }
            (RVal::Bytes(mut a), RVal::Bytes(b)) => {
                a.extend(b);
                Ok(RVal::Bytes(a))
            }
            (l, r) => Err(Diagnostic::error(
                "type-error",
                format!(
                    "operator `+` unsupported for {} and {}",
                    l.type_name(),
                    r.type_name()
                ),
            )
            .with_span(span)),
        }
    }

    fn eval_sub(&self, lhs: RVal, rhs: RVal, span: Span) -> Result<RVal, Diagnostic> {
        match (lhs, rhs) {
            (RVal::Int(a), RVal::Int(b)) => a.checked_sub(b).map(RVal::Int).ok_or_else(|| {
                Diagnostic::error("runtime-error", "integer overflow").with_span(span)
            }),
            (RVal::Float(a), RVal::Float(b)) => Ok(RVal::Float(a - b)),
            (RVal::Int(a), RVal::Float(b)) => Ok(RVal::Float(a as f64 - b)),
            (RVal::Float(a), RVal::Int(b)) => Ok(RVal::Float(a - b as f64)),
            (RVal::Duration(a), RVal::Duration(b)) => {
                a.checked_sub(b).map(RVal::Duration).ok_or_else(|| {
                    Diagnostic::error("runtime-error", "duration overflow").with_span(span)
                })
            }
            (RVal::Size(a), RVal::Size(b)) => a.checked_sub(b).map(RVal::Size).ok_or_else(|| {
                Diagnostic::error("runtime-error", "size underflow").with_span(span)
            }),
            (l, r) => Err(Diagnostic::error(
                "type-error",
                format!(
                    "operator `-` unsupported for {} and {}",
                    l.type_name(),
                    r.type_name()
                ),
            )
            .with_span(span)),
        }
    }

    fn eval_mul(&self, lhs: RVal, rhs: RVal, span: Span) -> Result<RVal, Diagnostic> {
        match (lhs, rhs) {
            (RVal::Int(a), RVal::Int(b)) => a.checked_mul(b).map(RVal::Int).ok_or_else(|| {
                Diagnostic::error("runtime-error", "integer overflow").with_span(span)
            }),
            (RVal::Float(a), RVal::Float(b)) => Ok(RVal::Float(a * b)),
            (RVal::Int(a), RVal::Float(b)) => Ok(RVal::Float(a as f64 * b)),
            (RVal::Float(a), RVal::Int(b)) => Ok(RVal::Float(a * b as f64)),
            (RVal::Duration(d), RVal::Int(k)) | (RVal::Int(k), RVal::Duration(d)) => {
                d.checked_mul(k).map(RVal::Duration).ok_or_else(|| {
                    Diagnostic::error("runtime-error", "duration overflow").with_span(span)
                })
            }
            (RVal::Duration(d), RVal::Float(k)) | (RVal::Float(k), RVal::Duration(d)) => {
                let res = d as f64 * k;
                if res.is_finite() && res >= i64::MIN as f64 && res <= i64::MAX as f64 {
                    Ok(RVal::Duration(res.round() as i64))
                } else {
                    Err(Diagnostic::error("runtime-error", "duration overflow").with_span(span))
                }
            }
            (RVal::Size(s), RVal::Int(k)) | (RVal::Int(k), RVal::Size(s)) if k >= 0 => s
                .checked_mul(k as u64)
                .map(RVal::Size)
                .ok_or_else(|| Diagnostic::error("runtime-error", "size overflow").with_span(span)),
            (RVal::Size(s), RVal::Float(k)) | (RVal::Float(k), RVal::Size(s)) if k >= 0.0 => {
                let res = s as f64 * k;
                if res.is_finite() && res <= u64::MAX as f64 {
                    Ok(RVal::Size(res.round() as u64))
                } else {
                    Err(Diagnostic::error("runtime-error", "size overflow").with_span(span))
                }
            }
            (l, r) => Err(Diagnostic::error(
                "type-error",
                format!(
                    "operator `*` unsupported for {} and {}",
                    l.type_name(),
                    r.type_name()
                ),
            )
            .with_span(span)),
        }
    }

    fn eval_div(&self, lhs: RVal, rhs: RVal, span: Span) -> Result<RVal, Diagnostic> {
        match (lhs, rhs) {
            (RVal::Int(a), RVal::Int(b)) => {
                if b == 0 {
                    return Err(
                        Diagnostic::error("runtime-error", "division by zero").with_span(span)
                    );
                }
                Ok(RVal::Int(a / b))
            }
            (RVal::Float(a), RVal::Float(b)) => {
                if b == 0.0 {
                    return Err(
                        Diagnostic::error("runtime-error", "division by zero").with_span(span)
                    );
                }
                Ok(RVal::Float(a / b))
            }
            (RVal::Int(a), RVal::Float(b)) => {
                if b == 0.0 {
                    return Err(
                        Diagnostic::error("runtime-error", "division by zero").with_span(span)
                    );
                }
                Ok(RVal::Float(a as f64 / b))
            }
            (RVal::Float(a), RVal::Int(b)) => {
                if b == 0 {
                    return Err(
                        Diagnostic::error("runtime-error", "division by zero").with_span(span)
                    );
                }
                Ok(RVal::Float(a / b as f64))
            }
            (RVal::Duration(d), RVal::Int(k)) => {
                if k == 0 {
                    return Err(
                        Diagnostic::error("runtime-error", "division by zero").with_span(span)
                    );
                }
                Ok(RVal::Duration(d / k))
            }
            (RVal::Duration(d), RVal::Float(k)) => {
                if k == 0.0 {
                    return Err(
                        Diagnostic::error("runtime-error", "division by zero").with_span(span)
                    );
                }
                Ok(RVal::Duration((d as f64 / k).round() as i64))
            }
            (RVal::Duration(a), RVal::Duration(b)) => {
                if b == 0 {
                    return Err(
                        Diagnostic::error("runtime-error", "division by zero").with_span(span)
                    );
                }
                Ok(RVal::Float(a as f64 / b as f64))
            }
            (RVal::Size(s), RVal::Int(k)) if k > 0 => Ok(RVal::Size(s / k as u64)),
            (RVal::Size(a), RVal::Size(b)) => {
                if b == 0 {
                    return Err(
                        Diagnostic::error("runtime-error", "division by zero").with_span(span)
                    );
                }
                Ok(RVal::Float(a as f64 / b as f64))
            }
            (l, r) => Err(Diagnostic::error(
                "type-error",
                format!(
                    "operator `/` unsupported for {} and {}",
                    l.type_name(),
                    r.type_name()
                ),
            )
            .with_span(span)),
        }
    }

    pub(crate) fn rval_equal(&mut self, a: &RVal, b: &RVal) -> Result<bool, Diagnostic> {
        match (a, b) {
            (RVal::Null, RVal::Null) => Ok(true),
            (RVal::Bool(x), RVal::Bool(y)) => Ok(x == y),
            (RVal::Int(x), RVal::Int(y)) => Ok(x == y),
            (RVal::Float(x), RVal::Float(y)) => Ok(x == y),
            (RVal::Int(x), RVal::Float(y)) => Ok((*x as f64) == *y),
            (RVal::Float(x), RVal::Int(y)) => Ok(*x == (*y as f64)),
            (RVal::Duration(x), RVal::Duration(y)) => Ok(x == y),
            (RVal::Size(x), RVal::Size(y)) => Ok(x == y),
            (RVal::Timestamp(x), RVal::Timestamp(y)) => Ok(x == y),
            (RVal::Bytes(x), RVal::Bytes(y)) => Ok(x == y),
            (RVal::String(x), RVal::String(y)) => Ok(x == y),
            (RVal::List(xs), RVal::List(ys)) => {
                if xs.len() != ys.len() {
                    return Ok(false);
                }
                for (x, y) in xs.iter().zip(ys.iter()) {
                    if !self.rval_equal(x, y)? {
                        return Ok(false);
                    }
                }
                Ok(true)
            }
            (RVal::Object(_), RVal::Object(_)) => {
                let va = self.manifest_value(a, "")?;
                let vb = self.manifest_value(b, "")?;
                Ok(va == vb)
            }
            _ => Ok(false),
        }
    }

    pub(crate) fn compare_rvals(
        &self,
        a: &RVal,
        b: &RVal,
        op: CmpOp,
        span: Span,
    ) -> Result<bool, Diagnostic> {
        let ord = match (a, b) {
            (RVal::Int(x), RVal::Int(y)) => x.cmp(y),
            (RVal::Float(x), RVal::Float(y)) => {
                x.partial_cmp(y).unwrap_or(std::cmp::Ordering::Equal)
            }
            (RVal::Int(x), RVal::Float(y)) => (*x as f64)
                .partial_cmp(y)
                .unwrap_or(std::cmp::Ordering::Equal),
            (RVal::Float(x), RVal::Int(y)) => x
                .partial_cmp(&(*y as f64))
                .unwrap_or(std::cmp::Ordering::Equal),
            (RVal::Duration(x), RVal::Duration(y)) => x.cmp(y),
            (RVal::Size(x), RVal::Size(y)) => x.cmp(y),
            (RVal::Timestamp(x), RVal::Timestamp(y)) => x.cmp(y),
            (RVal::String(x), RVal::String(y)) => x.cmp(y),
            (l, r) => {
                return Err(Diagnostic::error(
                    "type-error",
                    format!("cannot compare {} and {}", l.type_name(), r.type_name()),
                )
                .with_span(span));
            }
        };
        Ok(match op {
            CmpOp::Eq => ord == std::cmp::Ordering::Equal,
            CmpOp::Ne => ord != std::cmp::Ordering::Equal,
            CmpOp::Lt => ord == std::cmp::Ordering::Less,
            CmpOp::Le => ord != std::cmp::Ordering::Greater,
            CmpOp::Gt => ord == std::cmp::Ordering::Greater,
            CmpOp::Ge => ord != std::cmp::Ordering::Less,
        })
    }

    // ─── Constraint Checking & Manifestation ─────────────────────────────────

    fn eval_as_constraint(
        &mut self,
        expr: &Expr,
        env: &Rc<EnvFrame>,
        ctx: &EvalCtx,
    ) -> Result<Constraint, Diagnostic> {
        if let ExprKind::Binary {
            op: BinaryOp::Union,
            lhs,
            rhs,
        } = &expr.kind
        {
            let lc = self.eval_union_arm_constraint(lhs, env, ctx)?;
            let rc = self.eval_union_arm_constraint(rhs, env, ctx)?;
            let mut items = Vec::new();
            for c in [lc, rc] {
                match c {
                    Constraint::Union(inner) => items.extend(inner),
                    other => items.push(other),
                }
            }
            return Ok(Constraint::Union(items));
        }
        let val = self.eval_expr(expr, env, ctx)?;
        self.rval_to_constraint(val, expr.span)
    }

    fn eval_union_arm_constraint(
        &mut self,
        expr: &Expr,
        env: &Rc<EnvFrame>,
        ctx: &EvalCtx,
    ) -> Result<Constraint, Diagnostic> {
        if let ExprKind::Ident(name) = &expr.kind
            && env.get(name).is_none()
            && ctx.self_obj.as_ref().is_none_or(|o| o.find(name).is_none())
        {
            return Ok(Constraint::Literal(Value::String(name.clone())));
        }
        self.eval_as_constraint(expr, env, ctx)
    }

    fn rval_to_constraint(&mut self, val: RVal, span: Span) -> Result<Constraint, Diagnostic> {
        match val {
            RVal::Constraint(c) => Ok(c),
            RVal::Range {
                start,
                end,
                inclusive,
            } => Ok(Constraint::Range {
                start,
                end,
                inclusive,
            }),
            RVal::Null => Ok(Constraint::Literal(Value::Null)),
            RVal::Bool(b) => Ok(Constraint::Literal(Value::Bool(b))),
            RVal::Int(n) => Ok(Constraint::Literal(Value::Int(n))),
            RVal::Float(f) => Ok(Constraint::Literal(Value::Float(f))),
            RVal::Duration(d) => Ok(Constraint::Literal(Value::Duration(d))),
            RVal::Size(s) => Ok(Constraint::Literal(Value::Size(s))),
            RVal::Timestamp(ts) => Ok(Constraint::Literal(Value::Timestamp(ts))),
            RVal::Bytes(b) => Ok(Constraint::Literal(Value::Bytes(b))),
            RVal::String(s) => Ok(Constraint::Literal(Value::String(s))),
            other => Err(Diagnostic::error(
                "type-error",
                format!(
                    "{} cannot be used as a type or constraint",
                    other.type_name()
                ),
            )
            .with_span(span)),
        }
    }

    pub(crate) fn check_constraint(
        &mut self,
        val: &RVal,
        constraint: &Constraint,
        path: &str,
        span: Span,
        ctx: &EvalCtx,
    ) -> Result<(), Diagnostic> {
        match constraint {
            Constraint::Any => Ok(()),
            Constraint::Null => expect_type(matches!(val, RVal::Null), "null", val, path, span),
            Constraint::Bool => expect_type(matches!(val, RVal::Bool(_)), "bool", val, path, span),
            Constraint::Int => expect_type(matches!(val, RVal::Int(_)), "int", val, path, span),
            Constraint::Float => expect_type(
                matches!(val, RVal::Float(_) | RVal::Int(_)),
                "float",
                val,
                path,
                span,
            ),
            Constraint::Number => expect_type(
                matches!(val, RVal::Int(_) | RVal::Float(_)),
                "number",
                val,
                path,
                span,
            ),
            Constraint::String => {
                expect_type(matches!(val, RVal::String(_)), "text", val, path, span)
            }
            Constraint::Duration => expect_type(
                matches!(val, RVal::Duration(_)),
                "duration",
                val,
                path,
                span,
            ),
            Constraint::Size => expect_type(matches!(val, RVal::Size(_)), "size", val, path, span),
            Constraint::Timestamp => expect_type(
                matches!(val, RVal::Timestamp(_)),
                "timestamp",
                val,
                path,
                span,
            ),
            Constraint::Bytes => {
                expect_type(matches!(val, RVal::Bytes(_)), "bytes", val, path, span)
            }
            Constraint::Literal(expected) => {
                let actual = self.manifest_value(val, path)?;
                if &actual == expected {
                    Ok(())
                } else {
                    Err(constraint_err(
                        path,
                        format!(
                            "expected {}, got {}",
                            expected.repr_string(),
                            actual.repr_string()
                        ),
                        span,
                    ))
                }
            }
            Constraint::Range {
                start,
                end,
                inclusive,
            } => {
                let ge_start = self
                    .compare_rvals(val, start, CmpOp::Ge, span)
                    .map_err(|_| {
                        constraint_err(
                            path,
                            format!(
                                "value of type {} cannot be checked against range",
                                val.type_name()
                            ),
                            span,
                        )
                    })?;
                let end_op = if *inclusive { CmpOp::Le } else { CmpOp::Lt };
                let le_end = self.compare_rvals(val, end, end_op, span).map_err(|_| {
                    constraint_err(
                        path,
                        format!(
                            "value of type {} cannot be checked against range",
                            val.type_name()
                        ),
                        span,
                    )
                })?;
                if ge_start && le_end {
                    Ok(())
                } else {
                    let s_str = self.manifest_value(start, "")?.display_string();
                    let e_str = self.manifest_value(end, "")?.display_string();
                    let v_str = self.manifest_value(val, "")?.display_string();
                    let op_str = if *inclusive { ".." } else { "..<" };
                    Err(constraint_err(
                        path,
                        format!("value {v_str} is outside range {s_str}{op_str}{e_str}"),
                        span,
                    ))
                }
            }
            Constraint::List { elem, preds } => {
                let RVal::List(xs) = val else {
                    return Err(constraint_err(
                        path,
                        format!("expected list, got {}", val.type_name()),
                        span,
                    ));
                };
                for (i, item) in xs.iter().enumerate() {
                    let item_path = if path.is_empty() {
                        format!("[{i}]")
                    } else {
                        format!("{path}[{i}]")
                    };
                    self.check_constraint(item, elem, &item_path, span, ctx)?;
                }
                for p in preds {
                    self.check_pred(val, p, path, span)?;
                }
                Ok(())
            }
            Constraint::Map { key, val: v_con } => {
                let RVal::Object(obj) = val else {
                    return Err(constraint_err(
                        path,
                        format!("expected map/object, got {}", val.type_name()),
                        span,
                    ));
                };
                for i in 0..obj.fields.len() {
                    let kname = obj.fields[i].name.clone();
                    let child_path = join_path(path, &kname);
                    self.check_constraint(&RVal::String(kname), key, &child_path, span, ctx)?;
                    let fv = self.force_slot(obj, i, ctx, span)?;
                    self.check_constraint(&fv, v_con, &child_path, span, ctx)?;
                }
                Ok(())
            }
            Constraint::Union(alts) => {
                let mut errs = Vec::new();
                for alt in alts {
                    if self.check_constraint(val, alt, path, span, ctx).is_ok() {
                        return Ok(());
                    }
                    errs.push(describe_constraint(alt));
                }
                let v_str = self.manifest_value(val, "")?.repr_string();
                Err(constraint_err(
                    path,
                    format!("value {v_str} did not match any of: {}", errs.join(" | ")),
                    span,
                ))
            }
            Constraint::All(items) => {
                for item in items {
                    self.check_constraint(val, item, path, span, ctx)?;
                }
                Ok(())
            }
            Constraint::Pred(p) => self.check_pred(val, p, path, span),
            Constraint::Where { base, pred, env } => {
                self.check_constraint(val, base, path, span, ctx)?;
                let child_env = EnvFrame::new(Some(Rc::clone(env)));
                child_env.insert("_", val.clone());
                let res = self.eval_expr(pred, &child_env, ctx)?;
                let RVal::Bool(ok) = res else {
                    return Err(Diagnostic::error(
                        "type-error",
                        format!(
                            "`where` predicate must evaluate to bool, got {}",
                            res.type_name()
                        ),
                    )
                    .with_span(pred.span));
                };
                if ok {
                    Ok(())
                } else {
                    let v_str = self.manifest_value(val, "")?.repr_string();
                    Err(constraint_err(
                        path,
                        format!("value {v_str} failed `where` predicate"),
                        span,
                    ))
                }
            }
            Constraint::Schema(schema) => {
                let RVal::Object(obj) = val else {
                    return Err(constraint_err(
                        path,
                        format!("expected schema `{}`, got {}", schema.name, val.type_name()),
                        span,
                    ));
                };
                let applied = self.apply_schema(schema, obj, ctx, span)?;
                self.validate_object(&applied, path, ctx)?;
                Ok(())
            }
        }
    }

    fn check_pred(
        &mut self,
        val: &RVal,
        pred: &ConstraintPred,
        path: &str,
        span: Span,
    ) -> Result<(), Diagnostic> {
        match pred {
            ConstraintPred::Compare(op, bound) => {
                if !self.compare_rvals(val, bound, *op, span)? {
                    let v_str = self.manifest_value(val, "")?.repr_string();
                    let b_str = self.manifest_value(bound, "")?.repr_string();
                    return Err(constraint_err(
                        path,
                        format!("value {v_str} violates `{} {b_str}`", cmp_symbol(*op)),
                        span,
                    ));
                }
                Ok(())
            }
            ConstraintPred::Len(op, bound) => {
                let actual = match val {
                    RVal::String(s) => s.chars().count(),
                    RVal::Bytes(b) => b.len(),
                    RVal::List(xs) => xs.len(),
                    RVal::Object(obj) => obj.fields.len(),
                    other => {
                        return Err(constraint_err(
                            path,
                            format!(
                                "`len` constraint requires text, bytes, list, or object, got {}",
                                other.type_name()
                            ),
                            span,
                        ));
                    }
                };
                let ok = match op {
                    CmpOp::Eq => actual == *bound,
                    CmpOp::Ne => actual != *bound,
                    CmpOp::Lt => actual < *bound,
                    CmpOp::Le => actual <= *bound,
                    CmpOp::Gt => actual > *bound,
                    CmpOp::Ge => actual >= *bound,
                };
                if !ok {
                    return Err(constraint_err(
                        path,
                        format!("length {actual} violates `len {} {bound}`", cmp_symbol(*op)),
                        span,
                    ));
                }
                Ok(())
            }
            ConstraintPred::Matches { pattern, regex } => {
                let RVal::String(s) = val else {
                    return Err(constraint_err(
                        path,
                        format!("`match` requires text, got {}", val.type_name()),
                        span,
                    ));
                };
                if !regex.is_match(s) {
                    return Err(constraint_err(
                        path,
                        format!("text {s:?} does not match pattern `{pattern}`"),
                        span,
                    ));
                }
                Ok(())
            }
            ConstraintPred::StartsWith(prefix) => {
                let RVal::String(s) = val else {
                    return Err(constraint_err(path, "`starts_with` requires text", span));
                };
                if !s.starts_with(prefix) {
                    return Err(constraint_err(
                        path,
                        format!("text {s:?} must start with {prefix:?}"),
                        span,
                    ));
                }
                Ok(())
            }
            ConstraintPred::EndsWith(suffix) => {
                let RVal::String(s) = val else {
                    return Err(constraint_err(path, "`ends_with` requires text", span));
                };
                if !s.ends_with(suffix) {
                    return Err(constraint_err(
                        path,
                        format!("text {s:?} must end with {suffix:?}"),
                        span,
                    ));
                }
                Ok(())
            }
            ConstraintPred::Contains(needle) => match val {
                RVal::String(s) => {
                    let RVal::String(sub) = needle.as_ref() else {
                        return Err(constraint_err(
                            path,
                            "`contains` on text expects text",
                            span,
                        ));
                    };
                    if !s.contains(sub.as_str()) {
                        return Err(constraint_err(
                            path,
                            format!("text {s:?} must contain {sub:?}"),
                            span,
                        ));
                    }
                    Ok(())
                }
                RVal::List(xs) => {
                    let mut found = false;
                    for x in xs {
                        if self.rval_equal(x, needle)? {
                            found = true;
                            break;
                        }
                    }
                    if !found {
                        let n_str = self.manifest_value(needle, "")?.repr_string();
                        return Err(constraint_err(
                            path,
                            format!("list must contain {n_str}"),
                            span,
                        ));
                    }
                    Ok(())
                }
                _ => Err(constraint_err(
                    path,
                    "`contains` requires text or list",
                    span,
                )),
            },
            ConstraintPred::Unique => {
                let RVal::List(xs) = val else {
                    return Err(constraint_err(path, "`unique` requires list", span));
                };
                let mut seen: Vec<Value> = Vec::with_capacity(xs.len());
                for x in xs {
                    let v = self.manifest_value(x, path)?;
                    if seen.contains(&v) {
                        return Err(constraint_err(
                            path,
                            format!(
                                "list violates `unique` (duplicate element {})",
                                v.repr_string()
                            ),
                            span,
                        ));
                    }
                    seen.push(v);
                }
                Ok(())
            }
        }
    }

    pub(crate) fn validate_object(
        &mut self,
        obj: &Rc<ObjectThunk>,
        path: &str,
        ctx: &EvalCtx,
    ) -> Result<(), Diagnostic> {
        if obj.closed
            && let Some(allowed) = &obj.allowed_keys
        {
            for slot in &obj.fields {
                if !allowed.contains(&slot.name) {
                    let schema_label = obj.schema_name.as_deref().unwrap_or("schema");
                    let mut diag = Diagnostic::error(
                        "unknown-field",
                        format!(
                            "unknown field `{}` in closed {schema_label}",
                            join_path(path, &slot.name)
                        ),
                    )
                    .with_span(slot.span);
                    if let Some(best) = allowed
                        .iter()
                        .map(|k| (levenshtein(&slot.name, k), k))
                        .filter(|(d, _)| *d <= 2)
                        .min_by_key(|(d, _)| *d)
                        .map(|(_, k)| k)
                    {
                        diag = diag.with_note(format!("did you mean `{best}`?"));
                    }
                    return Err(diag);
                }
            }
        }

        for i in 0..obj.fields.len() {
            let slot_name = obj.fields[i].name.clone();
            let slot_optional = obj.fields[i].optional;
            let slot_span = obj.fields[i].span;
            let has_value = obj.fields[i].value.is_some();
            let field_path = join_path(path, &slot_name);

            if !has_value {
                if !slot_optional {
                    return Err(Diagnostic::error(
                        "missing-required-field",
                        format!("missing required field `{field_path}`"),
                    )
                    .with_span(slot_span));
                }
                continue;
            }

            let val = self.force_slot(obj, i, ctx, slot_span)?;
            if let RVal::Constraint(c) = val {
                if !slot_optional {
                    return Err(Diagnostic::error(
                        "missing-required-field",
                        format!(
                            "missing required field `{field_path}` (expected {})",
                            describe_constraint(&c)
                        ),
                    )
                    .with_span(slot_span));
                }
                continue;
            }

            let constraints = obj.fields[i].constraints.clone();
            for c in &constraints {
                self.check_constraint(&val, c, &field_path, slot_span, ctx)?;
            }
        }

        for chk in &obj.checks {
            self.run_check_thunk(obj, chk, path, ctx)?;
        }

        for wchk in &obj.when_checks {
            let chk_ctx = EvalCtx {
                self_obj: Some(Rc::clone(obj)),
                super_obj: obj.super_obj.clone(),
                super_thunk: None,
                file_id: ctx.file_id.clone(),
            };
            let res = self.eval_expr(&wchk.cond, &wchk.env, &chk_ctx)?;
            let RVal::Bool(ok) = res else {
                return Err(Diagnostic::error(
                    "type-error",
                    format!(
                        "`when` condition must evaluate to bool, got {}",
                        res.type_name()
                    ),
                )
                .with_span(wchk.span));
            };
            if ok {
                for chk in &wchk.checks {
                    self.run_check_thunk(obj, chk, path, ctx)?;
                }
            }
        }

        Ok(())
    }

    fn run_check_thunk(
        &mut self,
        obj: &Rc<ObjectThunk>,
        chk: &CheckThunk,
        path: &str,
        ctx: &EvalCtx,
    ) -> Result<(), Diagnostic> {
        let chk_ctx = EvalCtx {
            self_obj: Some(Rc::clone(obj)),
            super_obj: obj.super_obj.clone(),
            super_thunk: None,
            file_id: ctx.file_id.clone(),
        };
        let res = self.eval_expr(&chk.cond, &chk.env, &chk_ctx)?;
        let RVal::Bool(ok) = res else {
            return Err(Diagnostic::error(
                "type-error",
                format!(
                    "`check` condition must evaluate to bool, got {}",
                    res.type_name()
                ),
            )
            .with_span(chk.span));
        };
        if !ok {
            let msg = if let Some(m_expr) = &chk.message {
                let mv = self.eval_expr(m_expr, &chk.env, &chk_ctx)?;
                self.manifest_value(&mv, path)?.display_string()
            } else {
                "schema/object `check` invariant failed".to_owned()
            };
            let full_msg = if path.is_empty() {
                msg
            } else {
                format!("{path}: {msg}")
            };
            return Err(Diagnostic::error("check-failed", full_msg).with_span(chk.span));
        }
        Ok(())
    }

    pub(crate) fn manifest_value(&mut self, rval: &RVal, path: &str) -> Result<Value, Diagnostic> {
        self.tick_node()?;
        let ctx = EvalCtx::root(self.options.file_name.clone());
        match rval {
            RVal::Null => Ok(Value::Null),
            RVal::Bool(b) => Ok(Value::Bool(*b)),
            RVal::Int(n) => Ok(Value::Int(*n)),
            RVal::Float(f) => Ok(Value::Float(*f)),
            RVal::Duration(d) => Ok(Value::Duration(*d)),
            RVal::Size(s) => Ok(Value::Size(*s)),
            RVal::Timestamp(ts) => Ok(Value::Timestamp(ts.clone())),
            RVal::Bytes(b) => Ok(Value::Bytes(b.clone())),
            RVal::String(s) => Ok(Value::String(s.clone())),
            RVal::List(xs) => {
                let mut out = Vec::with_capacity(xs.len());
                for (i, item) in xs.iter().enumerate() {
                    let ipath = if path.is_empty() {
                        format!("[{i}]")
                    } else {
                        format!("{path}[{i}]")
                    };
                    out.push(self.manifest_value(item, &ipath)?);
                }
                Ok(Value::List(out))
            }
            RVal::Object(obj) => {
                self.validate_object(obj, path, &ctx)?;
                let mut out = Vec::new();
                let mut seen = BTreeSet::new();
                for i in 0..obj.fields.len() {
                    let name = obj.fields[i].name.clone();
                    if !seen.insert(name.clone()) {
                        continue;
                    }
                    if obj.fields[i].value.is_none() {
                        continue;
                    }
                    let fval = self.force_slot(obj, i, &ctx, obj.fields[i].span)?;
                    if matches!(fval, RVal::Constraint(_)) {
                        continue;
                    }
                    let fpath = join_path(path, &name);
                    let concrete = self.manifest_value(&fval, &fpath)?;
                    out.push((name, concrete));
                }
                Ok(Value::Object(out))
            }
            RVal::Range { .. } | RVal::Constraint(_) | RVal::Func(_) => Err(Diagnostic::error(
                "type-error",
                format!(
                    "cannot manifest non-data value of type {} into output",
                    rval.type_name()
                ),
            )),
        }
    }
}

fn constraint_allows_literal_str(c: &Constraint, target: &str) -> bool {
    match c {
        Constraint::Literal(Value::String(s)) => s == target,
        Constraint::Union(alts) => alts
            .iter()
            .any(|a| constraint_allows_literal_str(a, target)),
        Constraint::All(items) => items
            .iter()
            .any(|a| constraint_allows_literal_str(a, target)),
        _ => false,
    }
}

fn is_likely_constraint_expr(expr: &Expr) -> bool {
    match &expr.kind {
        ExprKind::GenericType { .. }
        | ExprKind::ListType { .. }
        | ExprKind::MapType { .. }
        | ExprKind::Unary {
            op: UnaryOp::Nullable,
            ..
        }
        | ExprKind::Where { .. }
        | ExprKind::Binary {
            op: BinaryOp::Union,
            ..
        } => true,
        ExprKind::Ident(name) => name.chars().next().is_some_and(char::is_uppercase),
        ExprKind::Call { callee, .. } => {
            matches!(
                &callee.kind,
                ExprKind::Ident(name) if name.chars().next().is_some_and(char::is_uppercase)
            ) || matches!(&callee.kind, ExprKind::GenericType { .. })
        }
        _ => false,
    }
}

fn expr_uses_self_or_super(expr: &Expr) -> bool {
    match &expr.kind {
        ExprKind::SelfRef | ExprKind::SuperRef => true,
        ExprKind::FieldAccess { target, .. } => expr_uses_self_or_super(target),
        ExprKind::Index { target, index } => {
            expr_uses_self_or_super(target) || expr_uses_self_or_super(index)
        }
        ExprKind::Unary { expr, .. } => expr_uses_self_or_super(expr),
        ExprKind::Binary { lhs, rhs, .. } => {
            expr_uses_self_or_super(lhs) || expr_uses_self_or_super(rhs)
        }
        ExprKind::Where { base, pred } => {
            expr_uses_self_or_super(base) || expr_uses_self_or_super(pred)
        }
        _ => false,
    }
}

fn attach_super(overlay: FieldThunk, base: FieldThunk) -> FieldThunk {
    match overlay {
        FieldThunk::Ast {
            expr,
            env,
            super_thunk,
        } => {
            let chained = match super_thunk {
                Some(inner) => Some(Box::new(attach_super(*inner, base))),
                None => Some(Box::new(base)),
            };
            FieldThunk::Ast {
                expr,
                env,
                super_thunk: chained,
            }
        }
        FieldThunk::Val(v) => FieldThunk::Val(v),
    }
}

fn join_path(prefix: &str, key: &str) -> String {
    if prefix.is_empty() {
        key.to_owned()
    } else {
        format!("{prefix}.{key}")
    }
}

fn expect_type(
    ok: bool,
    expected: &str,
    actual: &RVal,
    path: &str,
    span: Span,
) -> Result<(), Diagnostic> {
    if ok {
        Ok(())
    } else {
        Err(constraint_err(
            path,
            format!("expected {expected}, got {}", actual.type_name()),
            span,
        ))
    }
}

fn constraint_err(path: &str, msg: impl Into<String>, span: Span) -> Diagnostic {
    let msg = msg.into();
    let full = if path.is_empty() {
        msg
    } else {
        format!("{path}: {msg}")
    };
    Diagnostic::error("constraint-violation", full).with_span(span)
}

fn cmp_symbol(op: CmpOp) -> &'static str {
    match op {
        CmpOp::Eq => "==",
        CmpOp::Ne => "!=",
        CmpOp::Lt => "<",
        CmpOp::Le => "<=",
        CmpOp::Gt => ">",
        CmpOp::Ge => ">=",
    }
}

fn describe_constraint(c: &Constraint) -> String {
    match c {
        Constraint::Any => "any".to_owned(),
        Constraint::Null => "null".to_owned(),
        Constraint::Bool => "bool".to_owned(),
        Constraint::Int => "int".to_owned(),
        Constraint::Float => "float".to_owned(),
        Constraint::Number => "number".to_owned(),
        Constraint::String => "text".to_owned(),
        Constraint::Duration => "duration".to_owned(),
        Constraint::Size => "size".to_owned(),
        Constraint::Timestamp => "timestamp".to_owned(),
        Constraint::Bytes => "bytes".to_owned(),
        Constraint::Literal(v) => v.repr_string(),
        Constraint::Range {
            start,
            end,
            inclusive,
        } => {
            let s = match start.as_ref() {
                RVal::Int(n) => n.to_string(),
                RVal::Float(f) => format_float(*f),
                RVal::Duration(d) => format_duration(*d),
                RVal::Size(sz) => format_size(*sz),
                RVal::Timestamp(ts) => ts.clone(),
                _ => "?".to_owned(),
            };
            let e = match end.as_ref() {
                RVal::Int(n) => n.to_string(),
                RVal::Float(f) => format_float(*f),
                RVal::Duration(d) => format_duration(*d),
                RVal::Size(sz) => format_size(*sz),
                RVal::Timestamp(ts) => ts.clone(),
                _ => "?".to_owned(),
            };
            format!("{s}{}{e}", if *inclusive { ".." } else { "..<" })
        }
        Constraint::List { elem, .. } => format!("[{}]", describe_constraint(elem)),
        Constraint::Map { key, val } => {
            format!(
                "{{{}: {}}}",
                describe_constraint(key),
                describe_constraint(val)
            )
        }
        Constraint::Union(xs) => xs
            .iter()
            .map(describe_constraint)
            .collect::<Vec<_>>()
            .join(" | "),
        Constraint::All(xs) => xs
            .iter()
            .map(describe_constraint)
            .collect::<Vec<_>>()
            .join(" & "),
        Constraint::Pred(_) => "<predicate>".to_owned(),
        Constraint::Where { base, .. } => format!("{} where ...", describe_constraint(base)),
        Constraint::Schema(s) => s.name.clone(),
    }
}
