//! The body-lowering context and the desugarings that build arena nodes
//! programmatically: `LoweringContext` (arenas plus the parallel
//! `AstSourceMap`), the test registrar context, and the tagged-template elaboration. The tree readers live in
//! `lower_tree`.

use baml_base::Name;
use la_arena::Arena;
use text_size::TextRange;

use crate::{
    LoweringDiagnostic,
    ast::{
        ArrayExprElement, AstSourceMap, BinaryOp, CallArg, CatchArm, CatchArmId, Expr, ExprBody,
        ExprId, FunctionDefaults, LambdaDef, LambdaKind, LetOrigin, Literal, LoopOrigin, MatchArm,
        MatchArmId, ObjectExprField, ObjectExprMember, Param, PatId, Pattern, Stmt, StmtId,
        TemplateIfBranch, TemplateSegment, TypeAnnotId, TypeExpr, TypeExprKind,
    },
};

/// A reference to an environment variable found in source code (`env.VAR_NAME`).
// `PartialEq`/`Eq` let this participate in `FileAst`'s value equality, which
// gives the `file_ast` Salsa query early-cutoff (see `baml_compiler2_hir`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnvVarRef {
    /// The variable name (e.g., `"OPENAI_API_KEY"`).
    pub name: String,
    /// The text range of the entire `env.VAR_NAME` expression in the source.
    pub range: TextRange,
}

/// The type a `const NAME: …` sub-pattern denotes when it is a pure type
/// ascription: a type pattern, or an alternation of them (`const V: int |
/// string` parses its annotation as an or-pattern of types, which is the union
/// type).
/// Any structural sub-pattern is not an annotation.
pub(crate) fn ascription_type_expr(
    patterns: &la_arena::Arena<Pattern>,
    sub: PatId,
) -> Option<TypeExpr> {
    match &patterns[sub] {
        Pattern::Type(type_expr) => Some(type_expr.clone()),
        Pattern::Or(alternatives) => {
            let variants = alternatives
                .iter()
                .map(|&alternative| match &patterns[alternative] {
                    Pattern::Type(type_expr) => Some(type_expr.clone()),
                    _ => None,
                })
                .collect::<Option<Vec<_>>>()?;
            let span = variants
                .iter()
                .map(|variant| variant.span)
                .reduce(TextRange::cover)?;
            Some(TypeExpr {
                kind: crate::ast::TypeExprKind::Union { variants },
                span,
            })
        }
        _ => None,
    }
}

/// Every prefix the `"provider/model"` shorthand knows, as a string array
/// literal, for `ai.clients.resolve`'s error messages.
fn synthesize_shorthand_prefixes(ctx: &mut LoweringContext, span: TextRange) -> ExprId {
    let elements = crate::lower_cst::SHORTHAND_PROVIDERS
        .iter()
        .map(|(prefix, _)| {
            ctx.alloc_expr(Expr::Literal(Literal::String((*prefix).to_string())), span)
        })
        .map(ArrayExprElement::Item)
        .collect();
    ctx.alloc_expr(Expr::Array { elements }, span)
}

/// The runtime half of the `"provider/model"` shorthand, as a lambda:
///
/// ```text
/// (prefix: string, model: string) -> ai.Client? => match (prefix) {
///     "openai" => openai.ResponsesClient.new(model = model),
///     ...
///     _ => null,
/// }
/// ```
///
/// Generated from `SHORTHAND_PROVIDERS` and handed to `ai.clients.resolve` at
/// each call site (`complete_client_resolve_call`). The lambda's range is an
/// empty one at the call's end: lambda scopes are located by exact span within
/// their owner, so it must not share a range with any lambda written at the
/// call.
fn synthesize_shorthand_providers(ctx: &mut LoweringContext, span: TextRange) -> ExprId {
    let prefix_name = Name::new("prefix");
    let model_name = Name::new("model");
    let string_ty = || (TypeExprKind::String).at(span);
    let param = |name: &Name| Param {
        name: name.clone(),
        type_expr: Some(string_ty()),
        default: None,
        span,
        name_span: span,
    };

    let scrutinee = ctx.alloc_expr(Expr::Path(baml_base::Path::bare(prefix_name.clone())), span);
    let mut arms = Vec::with_capacity(crate::lower_cst::SHORTHAND_PROVIDERS.len() + 1);
    for (prefix, constructor) in crate::lower_cst::SHORTHAND_PROVIDERS {
        let pattern = ctx.alloc_pattern(
            Pattern::Type(
                (TypeExprKind::Literal {
                    value: baml_base::Literal::String((*prefix).to_string()),
                })
                .at(span),
            ),
            span,
        );
        let ctor_callee = ctx.alloc_expr(Expr::Path(constructor.clone()), span);
        let model = ctx.alloc_expr(Expr::Path(baml_base::Path::bare(model_name.clone())), span);
        let body = ctx.alloc_expr(
            Expr::Call {
                callee: ctor_callee,
                type_args: vec![],
                args: vec![CallArg::named("model", model)],
            },
            span,
        );
        arms.push(ctx.alloc_match_arm(
            MatchArm {
                pattern,
                guard: None,
                body,
            },
            span,
        ));
    }
    let wildcard = ctx.alloc_pattern(Pattern::Wildcard, span);
    let null = ctx.alloc_expr(Expr::Null, span);
    arms.push(ctx.alloc_match_arm(
        MatchArm {
            pattern: wildcard,
            guard: None,
            body: null,
        },
        span,
    ));
    let body = ctx.alloc_expr(
        Expr::Match {
            scrutinee,
            scrutinee_type: None,
            arms,
        },
        span,
    );

    let client_ty = TypeExprKind::named(baml_base::compiler_path!(ai.Client)).at(span);
    let return_type = (TypeExprKind::Optional {
        inner: Box::new(client_ty),
    })
    .at(span);
    let lambda_span = TextRange::empty(span.end());
    ctx.alloc_expr(
        Expr::Lambda(Box::new(LambdaDef {
            kind: LambdaKind::Anonymous,
            params: vec![param(&prefix_name), param(&model_name)],
            defaults: FunctionDefaults::empty(),
            return_type: Some(return_type),
            throws: None,
            body: Some(body),
            span: lambda_span,
        })),
        lambda_span,
    )
}

pub(crate) struct LoweringContext {
    pub(crate) exprs: Arena<Expr>,
    pub(crate) stmts: Arena<Stmt>,
    pub(crate) patterns: Arena<Pattern>,
    pub(crate) match_arms: Arena<MatchArm>,
    pub(crate) catch_arms: Arena<CatchArm>,
    pub(crate) type_annotations: Arena<TypeExpr>,
    /// Parallel span storage
    pub(crate) source_map: AstSourceMap,
    /// When set, `TEST_EXPR_DEF` and `TESTSET_DEF` nodes encountered during block
    /// lowering are converted to `<var>.register_test(...)` / `<var>.register_test_set(...)`
    /// calls using this variable name. This supports dynamic test generation inside
    /// `for`/`if` blocks inside a testset body.
    pub(crate) testset_collector_var: Option<Name>,
    /// The spawns seen so far in the `scope` block being lowered; `None`
    /// outside one, and in code that is a function of its own.
    pub(crate) scope_spawns: Option<Vec<ExprId>>,
    /// Diagnostics accumulated during lowering.
    pub(crate) diags: Vec<LoweringDiagnostic>,
    /// Environment variable references (`env.X`) found during lowering.
    pub(crate) env_var_refs: Vec<EnvVarRef>,
    /// Expressions that contain unwrapped `?.` operators and need an `OptionalChain` wrapper.
    /// Propagated up through chain-continuing nodes (`FieldAccess`, Index, Call, Optional*).
    pub(crate) needs_chain_wrap: std::collections::HashSet<ExprId>,
    /// When set, every node allocated via `alloc_expr`/`alloc_stmt`/
    /// `alloc_pattern` is recorded as compiler-synthesized in the source map.
    /// Scoped on around desugarings (e.g. backtick-template elaboration) so the
    /// generated nodes are distinguishable from the user-written ones they wrap
    /// — see [`AstSourceMap::synthetic_exprs`]. Consumed by inlay hints.
    pub(crate) synthesizing: bool,
    /// A file-scope binding's introducer keyword, which its caller checks
    /// itself: a global requires `const`. The body-level `const` warning
    /// skips this one token; a nested introducer, such as an alias chain's,
    /// still gets it.
    pub(crate) file_scope_introducer: Option<TextRange>,
    /// See [`ExprBody::tag_values`].
    pub(crate) tag_values: Vec<ExprId>,
}

/// The elaborated form of a single `${…}` interpolation in an untagged
/// backtick template (see [`LoweringContext::elaborate_default_interp`]):
/// either a *value* to concatenate, or — for a side-effect-only `${ let … }` —
/// the raw statements it runs (which yield ""). Returning the statements lets
/// the caller splice them into one enclosing concat scope so a `let` in one
/// segment is visible to later segments (BEP-049 §4 cross-site `let`).
enum InterpPart {
    Value(ExprId),
    Stmts(Vec<StmtId>),
}

impl LoweringContext {
    pub(crate) fn new() -> Self {
        Self {
            exprs: Arena::new(),
            stmts: Arena::new(),
            patterns: Arena::new(),
            match_arms: Arena::new(),
            catch_arms: Arena::new(),
            type_annotations: Arena::new(),
            source_map: AstSourceMap::new(),
            testset_collector_var: None,
            scope_spawns: None,
            diags: Vec::new(),
            env_var_refs: Vec::new(),
            needs_chain_wrap: std::collections::HashSet::new(),
            synthesizing: false,
            file_scope_introducer: None,
            tag_values: Vec::new(),
        }
    }

    /// Lower code that is a function of its own with `lower`: a `spawn` in it
    /// belongs to no `scope` around it.
    pub(crate) fn outside_scope<R>(&mut self, lower: impl FnOnce(&mut Self) -> R) -> R {
        let saved = self.scope_spawns.take();
        let result = lower(self);
        self.scope_spawns = saved;
        result
    }

    pub(crate) fn warn_const_introducer(&mut self, span: TextRange) {
        self.diags
            .push(LoweringDiagnostic::ConstBindingIntroducer { span });
    }

    pub(crate) fn alloc_expr(&mut self, expr: Expr, range: TextRange) -> ExprId {
        let lambda_parameter_spans = match &expr {
            Expr::Lambda(lambda) => Some(
                lambda
                    .params
                    .iter()
                    .map(|param| param.name_span)
                    .collect::<Vec<_>>(),
            ),
            _ => None,
        };
        let id = self.exprs.alloc(expr);
        self.source_map.expr_spans.alloc(range);
        if let Some(spans) = lambda_parameter_spans {
            self.source_map.lambda_parameter_spans.insert(id, spans);
        }
        if self.synthesizing {
            self.source_map.synthetic_exprs.insert(id);
        }
        id
    }

    pub(crate) fn alloc_stmt(&mut self, stmt: Stmt, range: TextRange) -> StmtId {
        let id = self.stmts.alloc(stmt);
        self.source_map.stmt_spans.alloc(range);
        if self.synthesizing {
            self.source_map.synthetic_stmts.insert(id);
        }
        id
    }

    pub(crate) fn alloc_pattern(&mut self, pattern: Pattern, range: TextRange) -> PatId {
        let id = self.patterns.alloc(pattern);
        self.source_map.pattern_spans.alloc(range);
        if self.synthesizing {
            self.source_map.synthetic_patterns.insert(id);
        }
        id
    }

    pub(crate) fn alloc_match_arm(&mut self, arm: MatchArm, range: TextRange) -> MatchArmId {
        let id = self.match_arms.alloc(arm);
        self.source_map.match_arm_spans.alloc(range);
        id
    }

    pub(crate) fn alloc_catch_arm(&mut self, arm: CatchArm, range: TextRange) -> CatchArmId {
        let id = self.catch_arms.alloc(arm);
        self.source_map.catch_arm_spans.alloc(range);
        id
    }

    pub(crate) fn alloc_type_annot(&mut self, ty: TypeExpr, range: TextRange) -> TypeAnnotId {
        let id = self.type_annotations.alloc(ty);
        self.source_map.type_annotation_spans.alloc(range);
        id
    }

    pub(crate) fn finish(
        self,
        root_expr: Option<ExprId>,
    ) -> (
        ExprBody,
        AstSourceMap,
        Vec<LoweringDiagnostic>,
        Vec<EnvVarRef>,
    ) {
        let body = ExprBody {
            exprs: self.exprs,
            stmts: self.stmts,
            patterns: self.patterns,
            match_arms: self.match_arms,
            catch_arms: self.catch_arms,
            type_annotations: self.type_annotations,
            tag_values: self.tag_values,
            root_expr,
        };
        (body, self.source_map, self.diags, self.env_var_refs)
    }

    /// Whether `expr` denotes a storage location an assignment can write
    /// through. `Missing` counts as assignable so a syntax error already
    /// reported for the target does not cascade into a second diagnostic.
    pub(crate) fn is_assignable_place(&self, expr: ExprId) -> bool {
        match &self.exprs[expr] {
            Expr::Path(_)
            | Expr::MemberAccess { .. }
            | Expr::Index { .. }
            | Expr::OptionalMemberAccess { .. }
            | Expr::OptionalIndex { .. }
            | Expr::Missing => true,
            Expr::OptionalChain { expr } => self.is_assignable_place(*expr),
            _ => false,
        }
    }

    // ============ Pattern lowering ============
    //
    // Structural walk of the new PATTERN CST. Lowers PATTERN/CHAIN/UNION/etc
    // nodes into the flat `Pattern` enum.
    //
    // Invariants enforced here:
    //   - 1-element CHAIN_PATTERN / UNION_PATTERN do not allocate a wrapper;
    //     they collapse to the single inner pattern. (The parser already
    //     refuses to produce them, but the lowering is defensive.)
    //   - `_` (in any position) lowers to `Pattern::Wildcard`, never
    //     `Bind { name: "_" }`.
    //   - PAREN_PATTERN evaporates — it was a parser disambiguator only.
    //   - Field shorthand `{ f }` materialises a `Bind { name: f }` pattern
    //     for `FieldPat.pat`, so consumers never see a missing-pattern shape.

    /// `ai.clients.resolve(selector)` is compiler-assisted: only the compiler
    /// knows every provider (every provider package depends on `ai`, so `ai`
    /// cannot name them), and the calling package reaches them all through
    /// the prelude. So at each call site the compiler appends the provider
    /// table — a constructor lambda and the list of prefixes it knows, both
    /// synthesized from `SHORTHAND_PROVIDERS`. A call that already passes them
    /// is left alone.
    // BUG: a WRITTEN call is recognized by its spelling before resolution:
    // `let ai = …; ai.clients.resolve(x)` — a local `ai` whose `clients`
    // field has a `resolve` method — is completed with the provider table
    // too, which breaks that call. The recognition belongs after HIR has read
    // the path's head (`PathHead::Package` of the `ai` package).
    pub(crate) fn complete_client_resolve_call(
        &mut self,
        callee: ExprId,
        mut args: Vec<CallArg>,
        span: TextRange,
    ) -> Vec<CallArg> {
        let is_resolve = matches!(
            &self.exprs[callee],
            Expr::Path(segments)
                if segments.len() == 3
                    && segments[0].as_str() == "ai"
                    && segments[1].as_str() == "clients"
                    && segments[2].as_str() == "resolve"
        );
        if is_resolve && args.len() == 1 {
            let providers = synthesize_shorthand_providers(self, span);
            args.push(CallArg::positional(providers));
            let prefixes = synthesize_shorthand_prefixes(self, span);
            args.push(CallArg::positional(prefixes));
        }
        args
    }

    pub(crate) fn finalize_call_args(
        lowered_args: Vec<(CallArg, Option<TextRange>)>,
    ) -> (Vec<CallArg>, Vec<(ExprId, TextRange)>) {
        let mut args = Vec::with_capacity(lowered_args.len());
        let mut label_spans = Vec::with_capacity(lowered_args.len());

        for (arg, label_span) in lowered_args {
            if let Some(label_span) = label_span {
                label_spans.push((arg.expr, label_span));
            }
            args.push(arg);
        }

        (args, label_spans)
    }

    pub(crate) fn record_call_arg_label_spans(
        &mut self,
        call_id: ExprId,
        label_spans: Vec<(ExprId, TextRange)>,
    ) {
        for (arg_expr, label_span) in label_spans {
            self.source_map
                .call_arg_label_spans
                .insert((call_id, arg_expr), label_span);
        }
    }

    // BUG: `env.X` is recognized by the parser, so a binding named `env` is
    // legal but unusable (`env.name` on a parameter `env: Config` reads the
    // environment); the same holds for a binding named `prompt` before a
    // tagged template. Neither is refused, and nothing says so.
    /// Build the desugared realization of an untagged backtick template: a
    /// left-folded `+` concatenation of the segments, with each `${expr}`
    /// wrapped in an implicit `.to_string()` (BEP §11), `${for}` lowered to an
    /// accumulator block, and `${if}` to a host if-chain. Operates on the
    /// already-lowered [`TemplateSegment`]s (reusing their `ExprId`s /
    /// `PatId`s), so the interpolation expressions are shared with the node's
    /// `segments` rather than re-lowered.
    pub(crate) fn elaborate_default_segments(
        &mut self,
        segments: &[TemplateSegment],
        span: TextRange,
    ) -> ExprId {
        if segments.is_empty() {
            return self.alloc_expr(Expr::Literal(Literal::String(String::new())), span);
        }
        // Lower each segment to either a *value* part (concatenated with `+`)
        // or, for a side-effect-only `${ let … }` interpolation, the raw
        // statements it declares. Hoisting those statements into one enclosing
        // concat scope (below) — rather than re-wrapping each in its own block —
        // is what lets a `let` in one segment be seen by a later `${…}` (BEP-049
        // §4 cross-site `let`), mirroring the single-scope discipline the
        // `${for}` accumulator already uses.
        let mut parts: Vec<InterpPart> = Vec::with_capacity(segments.len());
        let mut any_stmts = false;
        for seg in segments {
            let span = self.segment_span(seg).unwrap_or(span);
            let part = match seg {
                TemplateSegment::Text(s) => InterpPart::Value(
                    self.alloc_expr(Expr::Literal(Literal::String(s.clone())), span),
                ),
                TemplateSegment::Interp(e) => {
                    InterpPart::Value(self.elaborate_default_interp(*e, span))
                }
                // Spliced into the one enclosing concat scope rather than
                // wrapped in a block of their own, which is what lets a `let`
                // here be seen by a later `${…}` (BEP-049 §4 cross-site `let`).
                TemplateSegment::Effect { stmts, .. } => InterpPart::Stmts(stmts.clone()),
                TemplateSegment::For {
                    binding,
                    collection,
                    body,
                } => {
                    InterpPart::Value(self.elaborate_default_for(*binding, *collection, body, span))
                }
                TemplateSegment::CStyleFor {
                    init,
                    cond,
                    step,
                    body,
                } => InterpPart::Value(
                    self.elaborate_default_cstyle_for(*init, *cond, *step, body, span),
                ),
                TemplateSegment::If {
                    branches,
                    else_body,
                } => InterpPart::Value(self.elaborate_default_if(
                    branches,
                    else_body.as_deref(),
                    span,
                )),
            };
            if matches!(part, InterpPart::Stmts(_)) {
                any_stmts = true;
            }
            parts.push(part);
        }

        // Fast path: no side-effect-only segment, so there is nothing to hoist.
        // Keep the plain `+` fold — this preserves `Ty::Literal` for a constant
        // template (`` `abc` `` infers `Ty::Literal("abc")` so BEP §9 constant
        // folding still fires).
        if !any_stmts {
            let mut iter = parts.into_iter().map(|p| match p {
                InterpPart::Value(v) => v,
                InterpPart::Stmts(_) => unreachable!("no Stmts parts when !any_stmts"),
            });
            let first = iter.next().expect("non-empty by guard above");
            return iter.fold(first, |acc, next| {
                self.alloc_expr(
                    Expr::Binary {
                        op: BinaryOp::Add,
                        lhs: acc,
                        rhs: next,
                    },
                    span,
                )
            });
        }

        // Hoisting path: build `{ let acc = ""; <…>; acc }` where each value
        // part appends `acc = acc + part` and each side-effect-only segment
        // splices its statements in directly, so a `let` it binds stays visible
        // to every later segment. The accumulator name leads with a space so it
        // is unparseable as a user identifier and can never collide; name
        // resolution is plain string equality, so the synthesized references
        // still resolve to it.
        let after_span = TextRange::empty(span.end());
        let acc_name = Name::new(" __m3_concat");
        let acc_pat = self.alloc_pattern(
            Pattern::Bind {
                name: acc_name.clone(),
                subpat: None,
            },
            span,
        );
        let empty_init = self.alloc_expr(Expr::Literal(Literal::String(String::new())), span);
        let acc_let = self.alloc_stmt(
            Stmt::Let {
                pattern: acc_pat,
                initializer: Some(empty_init),
                origin: LetOrigin::Source,
                else_branch: None,
            },
            span,
        );
        let mut block_stmts: Vec<StmtId> = vec![acc_let];
        for part in parts {
            match part {
                InterpPart::Value(value) => {
                    let acc_lhs = self.alloc_expr(
                        Expr::Path(baml_base::Path::bare(acc_name.clone())),
                        after_span,
                    );
                    let acc_rhs = self.alloc_expr(
                        Expr::Path(baml_base::Path::bare(acc_name.clone())),
                        after_span,
                    );
                    let concat = self.alloc_expr(
                        Expr::Binary {
                            op: BinaryOp::Add,
                            lhs: acc_rhs,
                            rhs: value,
                        },
                        after_span,
                    );
                    let assign = self.alloc_stmt(
                        Stmt::Assign {
                            target: acc_lhs,
                            value: concat,
                        },
                        after_span,
                    );
                    block_stmts.push(assign);
                }
                InterpPart::Stmts(stmts) => block_stmts.extend(stmts),
            }
        }
        let acc_tail = self.alloc_expr(Expr::Path(baml_base::Path::bare(acc_name)), after_span);
        self.alloc_expr(
            Expr::Block {
                stmts: block_stmts,
                tail_expr: Some(acc_tail),
            },
            span,
        )
    }

    /// Elaborate a `${expr}` for the untagged path: wrap the inner block with
    /// `.to_string()` (BEP §11).
    fn elaborate_default_interp(&mut self, inner: ExprId, span: TextRange) -> ExprId {
        // Render the value via `baml.String.from(...)` — BAML's universal
        // renderer (BEP-049 §11), the primitive's companion named by identity
        // so a binding called `string` in scope does not capture it. It
        // dispatches `to_string` on the value's runtime class when that class
        // implements `baml.ToString`, otherwise falls back to a structural
        // rendering, so any `${expr}` renders without the type having to opt
        // into the interface.
        let callee = self.alloc_expr(
            Expr::Path(baml_base::compiler_path!(baml.String.from)),
            span,
        );
        self.alloc_expr(
            Expr::Call {
                callee,
                type_args: Vec::new(),
                args: vec![CallArg::positional(inner)],
            },
            span,
        )
    }

    /// The statements and tail of a `${…}` block that produces no value: it
    /// has no tail, or its tail is a syntactically-unit expression. The
    /// syntax decides which way an interpolation is read (BEP-049 §4); the
    /// checker then holds a unit one to the unit type.
    fn unit_interp(&self, inner: ExprId) -> Option<(&[StmtId], Option<ExprId>)> {
        match &self.exprs[inner] {
            Expr::Block { stmts, tail_expr } if tail_expr.is_none_or(|t| self.is_unit_tail(t)) => {
                Some((stmts, *tail_expr))
            }
            _ => None,
        }
    }

    /// The statements of a `${…}` block that produces no value. The block
    /// still runs for its effects — its tail too — so these are everything
    /// it does. Its tail is checked against the unit type rather than
    /// discarded: an `if` with no `else` whose branch produces a value is an
    /// error, not text that silently goes missing. `None` for an
    /// interpolation that has a value.
    pub(crate) fn unit_interp_stmts(
        &mut self,
        inner: ExprId,
        span: TextRange,
    ) -> Option<Vec<StmtId>> {
        let (stmts, tail) = self.unit_interp(inner)?;
        let mut stmts = stmts.to_vec();
        if let Some(t) = tail {
            // The check is the compiler's, not something the user wrote.
            let prev_synth = std::mem::replace(&mut self.synthesizing, true);
            stmts.push(self.unit_let(t, span));
            self.synthesizing = prev_synth;
        }
        Some(stmts)
    }

    /// `let _: null = <value>;`, binding a name no user identifier can
    /// spell: `value` is checked against the unit type and dropped.
    fn unit_let(&mut self, value: ExprId, span: TextRange) -> StmtId {
        let null = self.alloc_pattern(Pattern::Type(TypeExprKind::Null.at(span)), span);
        let pattern = self.alloc_pattern(
            Pattern::Bind {
                name: Name::new(" __unit"),
                subpat: Some(null),
            },
            span,
        );
        self.alloc_stmt(
            Stmt::Let {
                pattern,
                initializer: Some(value),
                origin: LetOrigin::Source,
                else_branch: None,
            },
            span,
        )
    }

    /// Is `expr` a syntactically unit-valued expression when it sits in a
    /// block's tail position? Only the implicit-unit forms qualify: an
    /// `if`/`if let` with no `else` branch (which evaluates to `null`), an
    /// `else if` chain that ends in one, or a nested block whose own tail is
    /// unit. `while`/`for`/assignment/`let`/`return`/`throw`/`break`/
    /// `continue` are lowered as `Stmt`s (never a `tail_expr`), so they're
    /// already covered by the no-tail case and need not appear here.
    fn is_unit_tail(&self, expr: ExprId) -> bool {
        match &self.exprs[expr] {
            Expr::If { else_branch, .. } | Expr::IfLet { else_branch, .. } => else_branch
                .is_none_or(|else_branch| {
                    matches!(
                        self.exprs[else_branch],
                        Expr::If { .. } | Expr::IfLet { .. }
                    ) && self.is_unit_tail(else_branch)
                }),
            Expr::Block { tail_expr, .. } => {
                tail_expr.map(|t| self.is_unit_tail(t)).unwrap_or(true)
            }
            _ => false,
        }
    }

    /// The place in the source of the code in `segments`, if there is any. What a
    /// block tag declares is in scope only there.
    fn segments_span(&self, segments: &[TemplateSegment]) -> Option<TextRange> {
        segments
            .iter()
            .filter_map(|segment| self.segment_span(segment))
            .reduce(TextRange::cover)
    }

    fn segment_span(&self, segment: &TemplateSegment) -> Option<TextRange> {
        let expr = |id: ExprId| self.source_map.expr_span(id);
        let stmt = |id: StmtId| self.source_map.stmt_span(id);
        let with_body = |head: TextRange, body: &[TemplateSegment]| {
            self.segments_span(body)
                .map_or(head, |body| head.cover(body))
        };
        match segment {
            TemplateSegment::Text(_) => None,
            TemplateSegment::Interp(block) | TemplateSegment::Effect { block, .. } => {
                Some(expr(*block))
            }
            TemplateSegment::For {
                binding,
                collection,
                body,
            } => {
                let head = self.source_map.pattern_span(*binding);
                Some(with_body(head.cover(expr(*collection)), body))
            }
            TemplateSegment::CStyleFor {
                init,
                cond,
                step,
                body,
            } => {
                let head = stmt(*init).cover(expr(*cond));
                let head = step.map_or(head, |step| head.cover(stmt(step)));
                Some(with_body(head, body))
            }
            TemplateSegment::If {
                branches,
                else_body,
            } => branches
                .iter()
                .map(|branch| with_body(expr(branch.condition), &branch.body))
                .chain(
                    else_body
                        .as_deref()
                        .and_then(|body| self.segments_span(body)),
                )
                .reduce(TextRange::cover),
        }
    }

    /// The place in the source of the `body` of an `${if}`. One without code is
    /// at the end of `condition`, which it is after: no name is looked up there.
    fn branch_span(&self, body: &[TemplateSegment], condition: ExprId) -> TextRange {
        self.segments_span(body)
            .unwrap_or_else(|| TextRange::empty(self.source_map.expr_span(condition).end()))
    }

    /// The place of the `${else}` body after `branches`.
    fn else_span(&self, body: &[TemplateSegment], branches: &[TemplateIfBranch]) -> TextRange {
        let last = branches
            .last()
            .unwrap_or_else(|| unreachable!("an `${{if}}` has a branch"));
        self.branch_span(body, last.condition)
    }

    /// Elaborate a `${for (p in c)}…${endfor}` to an accumulator block:
    /// `{ let acc = ""; for (p in c) { acc = acc + <body>; } acc }`.
    fn elaborate_default_for(
        &mut self,
        binding: PatId,
        collection: ExprId,
        body: &[TemplateSegment],
        span: TextRange,
    ) -> ExprId {
        let body_string = self.elaborate_default_segments(body, span);

        // Accumulator binding. The leading space makes the name unparseable as
        // a user identifier, so it can never collide with a user binding; name
        // resolution is plain string equality, so the synthesized references
        // below still resolve to it. References sit at an empty range after the
        // template so they land inside the let binding's visibility window.
        let after_span = TextRange::empty(span.end());
        let acc_name = Name::new(" __m3_for");
        let acc_pat = self.alloc_pattern(
            Pattern::Bind {
                name: acc_name.clone(),
                subpat: None,
            },
            span,
        );
        let empty_init = self.alloc_expr(Expr::Literal(Literal::String(String::new())), span);
        let let_stmt = self.alloc_stmt(
            Stmt::Let {
                pattern: acc_pat,
                initializer: Some(empty_init),
                origin: LetOrigin::Source,
                else_branch: None,
            },
            span,
        );

        let acc_path_lhs = self.alloc_expr(
            Expr::Path(baml_base::Path::bare(acc_name.clone())),
            after_span,
        );
        let acc_path_rhs = self.alloc_expr(
            Expr::Path(baml_base::Path::bare(acc_name.clone())),
            after_span,
        );
        let concat = self.alloc_expr(
            Expr::Binary {
                op: BinaryOp::Add,
                lhs: acc_path_rhs,
                rhs: body_string,
            },
            after_span,
        );
        let assign_stmt = self.alloc_stmt(
            Stmt::Assign {
                target: acc_path_lhs,
                value: concat,
            },
            after_span,
        );
        let loop_body = self.alloc_expr(
            Expr::Block {
                stmts: vec![assign_stmt],
                tail_expr: None,
            },
            after_span,
        );
        let for_stmt = self.alloc_stmt(
            Stmt::For {
                binding,
                collection,
                body: loop_body,
            },
            span,
        );
        let acc_tail = self.alloc_expr(Expr::Path(baml_base::Path::bare(acc_name)), after_span);
        self.alloc_expr(
            Expr::Block {
                stmts: vec![let_stmt, for_stmt],
                tail_expr: Some(acc_tail),
            },
            span,
        )
    }

    /// Elaborate a C-style `${for (let i = 0; cond; step)}…${endfor}` to an
    /// accumulator block, mirroring [`Self::elaborate_default_for`] but with the
    /// host C-style loop shape: `{ let acc = ""; let i = 0; while cond { acc =
    /// acc + <body>; } after { step }; acc }`. The `init` `let` declares the
    /// loop variable in scope for `cond`/body/`step` (same as `lower_c_style_for`).
    fn elaborate_default_cstyle_for(
        &mut self,
        init: StmtId,
        cond: ExprId,
        step: Option<StmtId>,
        body: &[TemplateSegment],
        span: TextRange,
    ) -> ExprId {
        let body_string = self.elaborate_default_segments(body, span);

        let after_span = TextRange::empty(span.end());
        let acc_name = Name::new(" __m3_for");
        let acc_pat = self.alloc_pattern(
            Pattern::Bind {
                name: acc_name.clone(),
                subpat: None,
            },
            span,
        );
        let empty_init = self.alloc_expr(Expr::Literal(Literal::String(String::new())), span);
        let acc_let = self.alloc_stmt(
            Stmt::Let {
                pattern: acc_pat,
                initializer: Some(empty_init),
                origin: LetOrigin::Source,
                else_branch: None,
            },
            span,
        );

        let acc_path_lhs = self.alloc_expr(
            Expr::Path(baml_base::Path::bare(acc_name.clone())),
            after_span,
        );
        let acc_path_rhs = self.alloc_expr(
            Expr::Path(baml_base::Path::bare(acc_name.clone())),
            after_span,
        );
        let concat = self.alloc_expr(
            Expr::Binary {
                op: BinaryOp::Add,
                lhs: acc_path_rhs,
                rhs: body_string,
            },
            after_span,
        );
        let assign_stmt = self.alloc_stmt(
            Stmt::Assign {
                target: acc_path_lhs,
                value: concat,
            },
            after_span,
        );
        let loop_body = self.alloc_expr(
            Expr::Block {
                stmts: vec![assign_stmt],
                tail_expr: None,
            },
            after_span,
        );
        let while_stmt = self.alloc_stmt(
            Stmt::While {
                condition: cond,
                body: loop_body,
                after: step,
                origin: LoopOrigin::For { init },
            },
            after_span,
        );
        let acc_tail = self.alloc_expr(Expr::Path(baml_base::Path::bare(acc_name)), after_span);
        self.alloc_expr(
            Expr::Block {
                stmts: vec![acc_let, init, while_stmt],
                tail_expr: Some(acc_tail),
            },
            span,
        )
    }

    /// Elaborate a `${if (c)}…${else if}…${else}…${endif}` chain to a host
    /// if-expression whose branch bodies are the concat of their segments.
    fn elaborate_default_if(
        &mut self,
        branches: &[TemplateIfBranch],
        else_body: Option<&[TemplateSegment]>,
        span: TextRange,
    ) -> ExprId {
        let mut current_else = match else_body {
            Some(b) => self.elaborate_default_segments(b, self.else_span(b, branches)),
            None => self.alloc_expr(Expr::Literal(Literal::String(String::new())), span),
        };
        for branch in branches.iter().rev() {
            let body = self.branch_span(&branch.body, branch.condition);
            let then_branch = self.elaborate_default_segments(&branch.body, body);
            current_else = self.alloc_expr(
                Expr::If {
                    condition: branch.condition,
                    then_branch,
                    else_branch: Some(current_else),
                },
                span,
            );
        }
        current_else
    }

    /// Build the desugared body of a tagged template — the closure the tag is
    /// invoked with. Produces a block that flattens the segments into
    /// `baml.TaggedString { parts, values }` (BEP §10): text runs accumulate
    /// into a `cur` string flushed into `parts` at each interpolation, each
    /// `${expr}` is pushed *raw* (uncoerced — §11) into `values`, and
    /// `${for}`/`${if}` drive runtime growth via real loops/branches.
    ///
    /// Built from the already-lowered [`TemplateSegment`]s (reusing their
    /// `ExprId`s/`PatId`s for interps, for-bindings, collections, conditions).
    /// The `parts`/`values`/`cur` synthetic locals use leading-space names so
    /// they can never collide with user identifiers; their references sit at an
    /// empty range after the template so they land inside each `let`'s
    /// visibility window (mirrors the untagged accumulator in
    /// `elaborate_default_for`).
    pub(crate) fn elaborate_tagged_body(
        &mut self,
        segments: &[TemplateSegment],
        span: TextRange,
    ) -> ExprId {
        let parts = Name::new(" __tt_parts");
        let values = Name::new(" __tt_values");
        let cur = Name::new(" __tt_cur");

        let mut stmts: Vec<StmtId> = Vec::new();
        // let __tt_parts: string[] = [];
        stmts.push(self.tt_let_typed_empty_list(&parts, TypeExprKind::String.at(span), span));
        // let __tt_values: unknown[] = [];
        stmts.push(self.tt_let_typed_empty_list(&values, TypeExprKind::Unknown.at(span), span));
        // let __tt_cur = "";
        let at = TextRange::empty(span.start());
        let cur_init = self.alloc_expr(Expr::Literal(Literal::String(String::new())), at);
        let cur_pat = self.alloc_pattern(
            Pattern::Bind {
                name: cur.clone(),
                subpat: None,
            },
            at,
        );
        stmts.push(self.alloc_stmt(
            Stmt::Let {
                pattern: cur_pat,
                initializer: Some(cur_init),
                origin: LetOrigin::Source,
                else_branch: None,
            },
            at,
        ));

        self.elaborate_tagged_walk(segments, &parts, &values, &cur, &mut stmts, span);

        // __tt_parts.push(__tt_cur);  — flush the trailing text run.
        let cur_ref = self.tt_path(&cur, span);
        stmts.push(self.tt_push_stmt(&parts, cur_ref, span));

        // baml.TaggedString { parts: __tt_parts, values: __tt_values }
        let parts_ref = self.tt_path(&parts, span);
        let values_ref = self.tt_path(&values, span);
        let tail = self.alloc_expr(
            Expr::Object {
                type_name: baml_base::compiler_path!(baml.TaggedString),
                type_args: Vec::new(),
                members: vec![
                    ObjectExprMember::Field(ObjectExprField::explicit(
                        Name::new("parts"),
                        parts_ref,
                    )),
                    ObjectExprMember::Field(ObjectExprField::explicit(
                        Name::new("values"),
                        values_ref,
                    )),
                ],
            },
            span,
        );

        self.alloc_expr(
            Expr::Block {
                stmts,
                tail_expr: Some(tail),
            },
            span,
        )
    }

    /// Emit the per-segment flatten statements into `stmts`. Recurses through
    /// `${for}` bodies and `${if}` branches, threading the same accumulator
    /// locals so the resulting `(parts, values)` honour the alternating
    /// `parts.len() == values.len() + 1` invariant across data-dependent
    /// lengths.
    fn elaborate_tagged_walk(
        &mut self,
        segments: &[TemplateSegment],
        parts: &Name,
        values: &Name,
        cur: &Name,
        stmts: &mut Vec<StmtId>,
        span: TextRange,
    ) {
        for seg in segments {
            let place = self.segment_span(seg).unwrap_or(span);
            match seg {
                TemplateSegment::Text(s) => {
                    // __tt_cur = __tt_cur + "<text>";
                    let lhs = self.tt_path(cur, span);
                    let rhs = self.alloc_expr(Expr::Literal(Literal::String(s.clone())), span);
                    let concat = self.alloc_expr(
                        Expr::Binary {
                            op: BinaryOp::Add,
                            lhs,
                            rhs,
                        },
                        span,
                    );
                    stmts.push(self.tt_assign(cur, concat, span));
                }
                TemplateSegment::Interp(e) => {
                    // __tt_parts.push(__tt_cur); __tt_cur = ""; __tt_values.push(<e>);
                    let cur_ref = self.tt_path(cur, span);
                    stmts.push(self.tt_push_stmt(parts, cur_ref, span));
                    let empty =
                        self.alloc_expr(Expr::Literal(Literal::String(String::new())), span);
                    stmts.push(self.tt_assign(cur, empty, span));
                    stmts.push(self.tt_push_stmt(values, *e, span));
                    self.tag_values.push(*e);
                }
                // No value to hand the tag: the text on either side joins.
                TemplateSegment::Effect { stmts: effect, .. } => {
                    stmts.extend(effect.iter().copied());
                }
                TemplateSegment::For {
                    binding,
                    collection,
                    body,
                } => {
                    // for (let p in c) { <walk body> }
                    let mut inner: Vec<StmtId> = Vec::new();
                    self.elaborate_tagged_walk(body, parts, values, cur, &mut inner, span);
                    let loop_body = self.alloc_expr(
                        Expr::Block {
                            stmts: inner,
                            tail_expr: None,
                        },
                        place,
                    );
                    stmts.push(self.alloc_stmt(
                        Stmt::For {
                            binding: *binding,
                            collection: *collection,
                            body: loop_body,
                        },
                        place,
                    ));
                }
                TemplateSegment::CStyleFor {
                    init,
                    cond,
                    step,
                    body,
                } => {
                    // { let i = 0; while cond { <walk body> } after { step } }
                    let mut inner: Vec<StmtId> = Vec::new();
                    self.elaborate_tagged_walk(body, parts, values, cur, &mut inner, span);
                    let loop_body = self.alloc_expr(
                        Expr::Block {
                            stmts: inner,
                            tail_expr: None,
                        },
                        place,
                    );
                    let while_stmt = self.alloc_stmt(
                        Stmt::While {
                            condition: *cond,
                            body: loop_body,
                            after: *step,
                            origin: LoopOrigin::For { init: *init },
                        },
                        place,
                    );
                    // Wrap `init` + `while` in a block so the loop variable is
                    // scoped to the loop, not the surrounding flatten body.
                    let block = self.alloc_expr(
                        Expr::Block {
                            stmts: vec![*init, while_stmt],
                            tail_expr: None,
                        },
                        place,
                    );
                    stmts.push(self.alloc_stmt(Stmt::Expr(block), place));
                }
                TemplateSegment::If {
                    branches,
                    else_body,
                } => {
                    // Build the if/else-if chain inside-out, each branch body a
                    // block of the walked statements (unit-valued).
                    let mut current_else: Option<ExprId> = else_body.as_deref().map(|eb| {
                        let mut s: Vec<StmtId> = Vec::new();
                        self.elaborate_tagged_walk(eb, parts, values, cur, &mut s, span);
                        let place = self.else_span(eb, branches);
                        self.alloc_expr(
                            Expr::Block {
                                stmts: s,
                                tail_expr: None,
                            },
                            place,
                        )
                    });
                    for branch in branches.iter().rev() {
                        let mut s: Vec<StmtId> = Vec::new();
                        self.elaborate_tagged_walk(&branch.body, parts, values, cur, &mut s, span);
                        let place = self.branch_span(&branch.body, branch.condition);
                        let then_branch = self.alloc_expr(
                            Expr::Block {
                                stmts: s,
                                tail_expr: None,
                            },
                            place,
                        );
                        let if_expr = self.alloc_expr(
                            Expr::If {
                                condition: branch.condition,
                                then_branch,
                                else_branch: current_else,
                            },
                            span,
                        );
                        current_else = Some(if_expr);
                    }
                    if let Some(if_expr) = current_else {
                        stmts.push(self.alloc_stmt(Stmt::Expr(if_expr), span));
                    }
                }
            }
        }
    }

    /// `let <name>: <elem>[] = []` with a leading-space (non-collidable) name.
    fn tt_let_typed_empty_list(&mut self, name: &Name, elem: TypeExpr, span: TextRange) -> StmtId {
        // Anchor the binding at the template start so its visibility window
        // (`visible_from == let.span.end`) begins at `span.start`, letting the
        // start-anchored accumulator references (see `tt_path`) resolve to it.
        let at = TextRange::empty(span.start());
        let list_ty = TypeExprKind::List {
            inner: Box::new(elem),
        }
        .at(span);
        let type_pat = self.alloc_pattern(Pattern::Type(list_ty), at);
        let pat = self.alloc_pattern(
            Pattern::Bind {
                name: name.clone(),
                subpat: Some(type_pat),
            },
            at,
        );
        let empty = self.alloc_expr(
            Expr::Array {
                elements: Vec::new(),
            },
            at,
        );
        self.alloc_stmt(
            Stmt::Let {
                pattern: pat,
                initializer: Some(empty),
                origin: LetOrigin::Source,
                else_branch: None,
            },
            at,
        )
    }

    /// A `Path` reference to a synthetic accumulator local. Anchored at an
    /// empty range at the *start* of the template — inside the closure's
    /// `ScopeKind::Lambda` range `[span.start, span.end)` (so it resolves) and
    /// `>=` each accumulator `let`'s visibility (also anchored at the start).
    /// `span.end` would be the exclusive scope boundary → out of scope.
    fn tt_path(&mut self, name: &Name, span: TextRange) -> ExprId {
        let at = TextRange::empty(span.start());
        self.alloc_expr(Expr::Path(baml_base::Path::bare(name.clone())), at)
    }

    /// `<name> = <value>;`
    fn tt_assign(&mut self, name: &Name, value: ExprId, span: TextRange) -> StmtId {
        let at = TextRange::empty(span.start());
        let target = self.alloc_expr(Expr::Path(baml_base::Path::bare(name.clone())), at);
        self.alloc_stmt(Stmt::Assign { target, value }, at)
    }

    /// `<name>.push(<arg>);` as a statement.
    fn tt_push_stmt(&mut self, name: &Name, arg: ExprId, span: TextRange) -> StmtId {
        let at = TextRange::empty(span.start());
        let recv = self.alloc_expr(Expr::Path(baml_base::Path::bare(name.clone())), at);
        let callee = self.alloc_expr(
            Expr::MemberAccess {
                base: recv,
                member: Name::new("push"),
            },
            at,
        );
        let call = self.alloc_expr(
            Expr::Call {
                callee,
                type_args: Vec::new(),
                args: vec![CallArg::positional(arg)],
            },
            at,
        );
        self.alloc_stmt(Stmt::Expr(call), at)
    }
}

/// Strip string delimiters from raw token text, decoding escape sequences.
pub(crate) fn strip_string_delimiters(text: &str) -> String {
    let text = text.trim();

    if text.starts_with('"') && text.ends_with('"') && text.len() >= 2 {
        crate::unescape_string_literal(&text[1..text.len() - 1])
    } else {
        text.to_string()
    }
}

/// The verbatim body of a raw `r"..."` string literal's text, or `None` if
/// the literal is unclosed (which is already a parse error).
pub(crate) fn strip_raw_string_delimiters(text: &str) -> Option<&str> {
    text.trim().strip_prefix("r\"")?.strip_suffix('"')
}
