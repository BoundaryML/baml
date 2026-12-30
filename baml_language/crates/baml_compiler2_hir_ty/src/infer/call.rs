//! Calls: callee resolution and argument checking.

use super::*;

impl<'db> InferenceContext<'db> {
    /// Call typing: direct calls to resolved functions instantiate the
    /// signature (explicit turbofish args, else fresh variables per generic
    /// param - the equality regime resolves them from argument bounds);
    /// calls through function-typed VALUES check against the value's type.
    /// Two argument passes: non-lambda args first, so lambda signatures can
    /// be deduced from already-resolved param types (S9).
    pub(super) fn infer_call(
        &mut self,
        body: &ExprBody,
        call: ExprId,
        callee: ExprId,
        args: &[baml_compiler2_ast::CallArg],
    ) -> Ty {
        let (callee_fn_ty, bound_receiver) = self.infer_callee(body, call, callee);
        self.report_mounted_reserved_call(call, callee);
        let ret = self.check_call_args(body, call, callee, &callee_fn_ty, bound_receiver, args);
        self.report_constant_regex_pattern(body, call, callee);
        ret
    }

    /// Whether `callee` names `baml.regex.new`.
    ///
    /// Both resolution roads are checked. Compiled from source (the usual case
    /// — the stdlib type-checks alongside user files) the callee is a
    /// `Free { func }` whose source `FunctionLoc` equals the one
    /// `baml.regex.new` resolves to. From a source-less package, its
    /// external declaration address identifies the trusted builtin slot.
    ///
    pub(super) fn is_regex_new(&mut self, callee: ExprId) -> bool {
        let resolution = self.result.callee_resolution(callee).cloned();
        match resolution {
            Some(MemberResolution::Free {
                func: DeclRef::Source(func),
            }) => {
                matches!(
                    self.lang_value(baml_base::LangPackage::Baml, &["regex"], "new"),
                    Some(ResolvedValue::Source(Definition::Function(target)))
                        if target == func
                )
            }
            Some(MemberResolution::Free {
                func: DeclRef::External(external),
            }) => matches!(
                external.slot(self.db),
                crate::callable::ExternalCallTarget::Free { function }
                    if self.lang().is(baml_base::LangPackage::Baml, function.root())
                        && function.namespace().len() == 1
                        && function.namespace()[0].as_str() == "regex"
                        && function.name().as_str() == "new"
            ),
            _ => false,
        }
    }

    /// Compile a constant `baml.regex.new` pattern now, so a typo in a
    /// literal is a source diagnostic instead of a throw the program has to
    /// reach to discover.
    ///
    /// The check goes through the same `sys_regex::Program::compile` the
    /// runtime uses, so it cannot drift: a pattern accepted here is accepted
    /// there, with the same classification and message. A dynamically built
    /// pattern is left alone — `baml.regex.Error` and its span are what that
    /// case has.
    pub(super) fn report_constant_regex_pattern(
        &mut self,
        body: &ExprBody,
        call: ExprId,
        callee: ExprId,
    ) {
        // Use the same parameter bindings as lowering, including reordered
        // named arguments. An unbound duplicate must not replace the pattern
        // or dialect that the call will actually use.
        let Some(plan) = self.result.call_plans.get(&call) else {
            return;
        };
        let provided = |index| {
            plan.bindings.iter().find_map(|binding| match binding {
                ParamBinding::Provided { param_index, arg } if *param_index == index => Some(*arg),
                _ => None,
            })
        };
        let (Some(expr), backtracking_arg) = (provided(0), provided(1)) else {
            return;
        };
        let Expr::Literal(Literal::String(pattern)) = &body.exprs[expr] else {
            return;
        };
        if !self.is_regex_new(callee) {
            return;
        }

        // The dialect follows the `backtracking` argument when it is itself
        // constant. When it is computed, only a pattern *both* dialects reject
        // is reported — flagging one that a `backtracking = true` call would
        // have accepted would be a false positive.
        let backtracking = backtracking_arg.map_or(Some(false), |arg| match &body.exprs[arg] {
            Expr::Literal(Literal::Bool(value)) => Some(*value),
            _ => None,
        });
        let error = match backtracking {
            Some(backtracking) => sys_regex::Program::compile(pattern, backtracking).err(),
            None => sys_regex::Program::compile(pattern, false)
                .err()
                .and_then(|_| sys_regex::Program::compile(pattern, true).err()),
        };
        let Some(error) = error else {
            return;
        };
        // The engine reports a byte offset into the pattern; the user reads
        // characters, and `baml.regex.Error` reports codepoints too.
        let offset = error
            .span
            .map(|(start, _)| sys_regex::char_offsets(pattern, &[start])[0]);
        self.report_error(
            expr,
            TirTypeError::InvalidRegexPattern {
                kind: error.kind,
                message: error.message,
                offset,
            },
        );
    }

    pub(super) fn report_mounted_reserved_call(&mut self, call: ExprId, callee: ExprId) {
        let Some(DeclRef::External(function)) = self
            .result
            .member_resolutions
            .get(&callee)
            .and_then(|resolution| resolution.callable(self.db))
        else {
            return;
        };
        let row = extern_function_row(self.db, function);
        // Trust is decided by the package the row's ADDRESS lives in, never
        // by the heads the row's own `target` spells.
        let trusted_callsite_lowering = row
            .builtin_kind
            .is_some_and(baml_compiler2_ast::BuiltinKind::lowers_at_call_site)
            && baml_compiler2_hir::package::is_precompiled_stdlib(
                self.db,
                function.package(self.db),
            );
        if row.linkability == crate::callable::ExternalLinkability::ReservedBuiltin
            && !trusted_callsite_lowering
        {
            self.report_error(
                call,
                TirTypeError::MountedPackageCallUnsupported {
                    path: external_target_path(&self.viewpoint(), &function.slot(self.db)),
                },
            );
        }
    }

    pub(super) fn validate_runtime_type_operand(&mut self, body: &ExprBody, operand: ExprId) {
        if !self.validated_runtime_operands.insert(operand) {
            return;
        }
        let got = self.infer_expr(body, operand, &Expectation::None);
        // A diagnosed operand stays quiet. Nothing else is exempt: an
        // `unknown` must be narrowed to a type with `match` or `is` before it
        // binds, since a value the checker has not typed may not be erased
        // into the frame and fail at run time. An open operand deposits the
        // contract as a bound and is re-judged here once it solves.
        if got.has_error() {
            return;
        }
        // A builder's pending type is not a type until the builder is built,
        // and binding it then could fail at run time; it gets its own message
        // naming the fix.
        let pending_type = matches!(got.kind(), InferTy::Class(name, _)
            if self
                .lang_decl(baml_base::LangPackage::Reflect, &["class"], "PendingType")
                .is_some_and(|pending| pending == *name));
        if pending_type {
            self.report_error(operand, TirTypeError::LetTypePendingOperand);
            return;
        }
        // The operand contract is `reflect.Type | reflect.TypeView`: a kind
        // view is accepted and converts to the `type` value it wraps at the
        // VM's type-operand boundary — the same explicit-computation-point
        // model as `int + float`, never a subtyping edge.
        let expected = Ty::intern(InferTy::Union(Box::new([
            Ty::intern(InferTy::Type),
            self.lang_interface_ty(baml_base::LangPackage::Reflect, &[], "TypeView"),
        ])));
        // The ordinary checking road: a ground mismatch is recorded here, an
        // open operand is re-judged at finish once its variable solves.
        self.check_inferred(operand, got, &expected);
    }

    /// The argument/return half of a call, shared by ordinary calls and
    /// `?.()` (which strips the callee's null first): labeled args match
    /// by name, lambdas check in the second pass, the callee's throws
    /// join the effect channel.
    pub(super) fn check_call_args(
        &mut self,
        body: &ExprBody,
        call: ExprId,
        callee: ExprId,
        callee_fn_ty: &Ty,
        bound_receiver: bool,
        args: &[baml_compiler2_ast::CallArg],
    ) -> Ty {
        let mut seen_trace = false;
        let mut ordinary_args = Vec::with_capacity(args.len());
        for arg in args {
            if arg
                .label
                .as_ref()
                .is_some_and(|label| label.as_str() == "$trace")
            {
                if seen_trace {
                    self.report_error(
                        arg.expr,
                        TirTypeError::DuplicateNamedArgument {
                            name: Name::new("$trace"),
                        },
                    );
                }
                seen_trace = true;
                let expected =
                    self.lang()
                        .get(baml_base::LangPackage::Trace)
                        .map_or_else(Ty::error, |root| {
                            syntactic_union(&["Options", "ReservedSpan"].map(|name| {
                                crate::lower::class_ty(
                                    self.lang(),
                                    baml_type::DeclName::in_root(root, vec![], Name::new(name)),
                                    Vec::new(),
                                )
                            }))
                        });
                self.check_expr(body, arg.expr, &expected);
            } else {
                if seen_trace && arg.label.is_none() {
                    self.report_error(arg.expr, TirTypeError::PositionalArgumentAfterNamed);
                }
                ordinary_args.push(arg.clone());
            }
        }
        if seen_trace {
            let callable = self
                .result
                .callee_resolution(callee)
                .and_then(|resolution| resolution.callable(self.db));
            let unsupported = match callable {
                Some(DeclRef::Source(function)) => matches!(
                    baml_compiler2_hir::body::function_body(self.db, function).as_ref(),
                    baml_compiler2_hir::body::FunctionBody::Builtin(_)
                ),
                Some(DeclRef::External(function)) => extern_function_row(self.db, function)
                    .builtin_kind
                    .is_some(),
                None => false,
            };
            if unsupported {
                self.report_error(call, TirTypeError::TraceUnsupportedCall);
            }
        }
        let args = ordinary_args.as_slice();
        // The call is a STRUCTURE demand on the callee (rustc's
        // `check_call` structurally resolves before matching
        // callability): `inc2` holding a still-unsolved `?T` bounded
        // by a function type forces here, exactly as a method
        // receiver would.
        let callee_fn_ty = &self.structurally_resolve(callee_fn_ty);
        let InferTy::Function {
            params,
            ret,
            throws,
            ..
        } = callee_fn_ty.kind()
        else {
            // Not callable (or not yet typed): visit the args, sentinel out.
            // A callee already carrying error/vars is a cascade, not a
            // second finding - EXCEPT a union whose error members are mere
            // recovery arms: the concrete remainder (`int` of `int |
            // <unresolved>`) is still provably not callable, and that
            // finding stands on its own (E0006).
            let concrete_uncallable_union = || match callee_fn_ty.kind() {
                InferTy::Union(members) => {
                    let clean: Vec<Ty> = members
                        .iter()
                        .filter(|member| !member.has_error())
                        .cloned()
                        .collect();
                    (!clean.is_empty()
                        && clean.iter().all(|member| {
                            !member.has_infer()
                                && !matches!(
                                    member.kind(),
                                    InferTy::Function { .. } | InferTy::Unknown
                                )
                        }))
                    .then(|| syntactic_union(&clean))
                }
                _ => None,
            };
            // A value typed `unknown` is not callable, and saying so is
            // this diagnostic's whole job - the top type is not a cascade.
            // Only a genuine one (an errored callee, or one still carrying
            // inference vars) stays quiet.
            if !callee_fn_ty.has_error() && !callee_fn_ty.has_infer() {
                self.report(PendingDiag::NotCallable {
                    expr: callee,
                    ty: callee_fn_ty.clone(),
                });
            } else if let Some(clean) = concrete_uncallable_union() {
                self.report(PendingDiag::NotCallable {
                    expr: callee,
                    ty: clean,
                });
            }
            for arg in args {
                self.infer_expr(body, arg.expr, &Expectation::None);
            }
            return Ty::error();
        };
        let callee_throws = throws.clone();
        // An `unknown` effect is worth explaining if a closed clause later
        // refuses it (E0096). The violation reports at the callee, or at the
        // call when an enclosing `catch` re-records what its arms left.
        if matches!(callee_throws.kind(), InferTy::Unknown)
            && let Some(param) = self.unknown_throws_param_of_callee(callee)
        {
            if param.callee.is_none() {
                self.own_unknown_param_callees
                    .insert(callee, param.param.clone());
            }
            self.unknown_throws_params.insert(callee, param.clone());
            self.unknown_throws_params.insert(call, param);
        }
        self.record_throw(callee, &callee_throws);
        // A bound method call: the receiver already fills the `self` slot,
        // so written arguments match against the remaining parameters.
        let params: Vec<baml_type::interned::InferFunctionParamTy> = params
            .iter()
            .skip(usize::from(bound_receiver))
            .cloned()
            .collect();
        let ret = ret.clone();
        let param_specs: Vec<crate::call_args::CallParamSpec<'_>> = params
            .iter()
            .map(|param| crate::call_args::CallParamSpec {
                name: param.name.as_ref(),
                mode: param.mode,
            })
            .collect();
        let match_result = crate::call_args::match_call_args(args, &param_specs);
        let is_lambda_arg =
            |arg: &baml_compiler2_ast::CallArg| matches!(body.exprs[arg.expr], Expr::Lambda(_));
        for pass in 0..2 {
            for (index, arg) in args.iter().enumerate() {
                if (pass == 0) == is_lambda_arg(arg) {
                    continue;
                }
                match match_result.matched[index] {
                    Some(param_index) => {
                        self.check_expr(body, arg.expr, &params[param_index].ty);
                    }
                    None => {
                        // Extra argument: the arity diagnostic is S17's.
                        self.infer_expr(body, arg.expr, &Expectation::None);
                    }
                }
            }
        }
        {
            if !match_result.arity_issues.is_empty() {
                for issue in &match_result.arity_issues {
                    match issue {
                        crate::call_args::CallArgIssue::ArgCountMismatch { expected, got } => {
                            self.report_error(
                                call,
                                TirTypeError::ArgumentCountMismatch {
                                    expected: *expected,
                                    got: *got,
                                },
                            );
                        }
                        crate::call_args::CallArgIssue::MissingNamedArg { name } => {
                            self.report_error(
                                call,
                                TirTypeError::MissingRequiredArgument { name: name.clone() },
                            );
                        }
                        _ => {}
                    }
                }
                // The arity report owns every class the parameters carry:
                // a slot only a missing argument would have determined is
                // its cascade, not a "cannot infer" of its own.
                for param in &params {
                    self.table.taint_vars_in(&param.ty);
                }
            }
            for issue in &match_result.form_issues {
                match issue {
                    crate::call_args::CallArgIssue::DuplicateNamedArg { expr, name, .. } => {
                        self.report_error(
                            *expr,
                            TirTypeError::DuplicateNamedArgument { name: name.clone() },
                        );
                    }
                    crate::call_args::CallArgIssue::PositionalAfterNamed { expr, .. } => {
                        self.report_error(*expr, TirTypeError::PositionalArgumentAfterNamed);
                    }
                    crate::call_args::CallArgIssue::PositionalDefaultedArg {
                        expr, name, ..
                    } => {
                        self.report_error(
                            *expr,
                            TirTypeError::DefaultedParamPassedPositionally { name: name.clone() },
                        );
                    }
                    crate::call_args::CallArgIssue::UnknownNamedArg { name, .. } => {
                        self.report_error(
                            call,
                            TirTypeError::UnknownNamedArgument { name: name.clone() },
                        );
                    }
                    _ => {}
                }
            }
        }
        let slots = match_result.slots;
        let bindings: Vec<ParamBinding> = slots
            .iter()
            .enumerate()
            .filter_map(|(param_index, slot)| match slot {
                Some(arg) => Some(ParamBinding::Provided {
                    param_index,
                    arg: *arg,
                }),
                None => match &params[param_index] {
                    param if param.mode == baml_type::FunctionParamMode::Optional => param
                        .name
                        .clone()
                        .map(|param_name| ParamBinding::OmittedDefault {
                            param_index,
                            param_name,
                        }),
                    _ => None,
                },
            })
            .collect();
        let plan = self.result.call_plans.entry(call).or_default();
        plan.argument_layout =
            baml_type::CallLayout::from_modes(params.iter().map(|p| (p.name.clone(), p.mode)));
        plan.bindings = bindings;
        ret
    }

    /// The callee's (instantiated) function type, plus whether its first
    /// parameter is already bound to a receiver (`xs.push(1)` checks `1`
    /// against `item`, not `self`). Direct function references and
    /// type-qualified method paths instantiate here because their
    /// instantiation reads the CALL site's turbofish, which a bare value
    /// does not have; bound method callees resolve through
    /// `method_resolution`; everything else is whatever the expression
    /// infers to.
    pub(super) fn infer_callee(
        &mut self,
        body: &ExprBody,
        call: ExprId,
        callee: ExprId,
    ) -> (Ty, bool) {
        // A FULLY-qualified direct call (`(Box as Sized).pick(a, b)`): the
        // call site supplies the turbofish, and `self` stays the written
        // first argument (no bound receiver), the UFCS shape.
        if let Expr::QualifiedPath { member, .. } = &body.exprs[callee] {
            let member = member.clone();
            let fn_ty =
                self.qualified_path_value(callee, &member, OwnArgs::Call(call), Some(callee));
            self.result.type_of_expr.insert(callee, fn_ty.clone());
            return (fn_ty, false);
        }
        // An INTERFACE-qualified direct call
        // (`IqDescribable.describe(t)`): turbofish-aware instantiation
        // with bounds registered - `Self`'s implements-bound becomes an
        // obligation the argument discharges.
        if let Expr::Path(segments) = &body.exprs[callee]
            && segments.len() >= 2
            && (!self.path_resolves_locally(callee)
                || self.qualified_path_root_is_top_level_let(segments))
        {
            let segments = segments.clone();
            let head = self.item_head(callee, &segments);
            let (prefix, member) = segments.split_at(segments.len() - 1);
            if let Some(fn_ty) = self.interface_static_value(
                head,
                prefix,
                &member[0],
                OwnArgs::Call(call),
                call,
                Some(callee),
            ) {
                self.result.type_of_expr.insert(callee, fn_ty.clone());
                return (fn_ty, false);
            }
        }
        // `default.m(..)` inside an `implements` block: delegation to
        // the interface's DEFAULT implementation - a scoped receiver
        // like `self`, resolved from the body owner, never the value
        // namespace. A local named `default` shadows it.
        if let Expr::Path(segments) = &body.exprs[callee]
            && let [root, member] = segments.segments()
            && root.as_str() == "default"
            && !self.path_resolves_locally(callee)
        {
            let member = member.clone();
            if let Some(interface_member) = self.default_member(&member) {
                let (ty, bound) = self.interface_member_callee(interface_member, call, true);
                self.result.type_of_expr.insert(callee, ty.clone());
                return (ty, bound);
            }
        }
        if let Expr::Path(segments) = &body.exprs[callee]
            && (!self.path_resolves_locally(callee)
                || self.qualified_path_root_is_top_level_let(segments))
            && let head = self.item_head(callee, segments)
            && !self.template_param_heads(head, segments)
        {
            // A type parameter or scoped `type` binding at the head shadows
            // every item, as in Rust: the path names no package's function,
            // so the head is read as a plain name below.
            let head = if self.scoped_type_param_heads(head, segments) {
                PathHead::Plain
            } else {
                head
            };
            // A path that names a function is a direct call.
            if let Some(ResolvedValue::Source(
                baml_compiler2_hir::contributions::Definition::Function(function),
            )) = self.lower.resolve_value(head, segments)
            {
                let signature = function_signature(self.db, function);
                let callee_name = baml_compiler2_hir::item_data::function_data(self.db, function)
                    .name
                    .clone();
                let instantiation = self.instantiation_args_at(
                    call,
                    &signature.generic_params,
                    Some(&callee_name),
                    crate::lower::TypePosition::Existential,
                );
                let instantiation = self.write_call_type_args(call, &instantiation, 0);
                self.register_callable_instantiation(
                    DeclRef::Source(function),
                    &instantiation,
                    call,
                );
                let fn_ty = instantiate_callable_signature(
                    self.db,
                    DeclRef::Source(function),
                    &instantiation,
                );
                self.result.type_of_expr.insert(callee, fn_ty.clone());
                self.write_member_resolution(
                    callee,
                    MemberResolution::Free {
                        func: DeclRef::Source(function),
                    },
                );
                return (fn_ty, false);
            }
            if let Some(ResolvedValue::External(function)) =
                self.lower.resolve_value(head, segments)
            {
                let callable = DeclRef::External(function);
                let row = extern_function_row(self.db, function);
                let instantiation = self.instantiation_args_at(
                    call,
                    &row.generic_params,
                    Some(&row.name),
                    crate::lower::TypePosition::Existential,
                );
                let instantiation = self.write_call_type_args(call, &instantiation, 0);
                self.register_callable_instantiation(callable, &instantiation, call);
                let fn_ty = instantiate_callable_signature(self.db, callable, &instantiation);
                self.result.type_of_expr.insert(callee, fn_ty.clone());
                self.write_member_resolution(callee, MemberResolution::Free { func: callable });
                return (fn_ty, false);
            }
            // A type-qualified method path (`Array.filled(3, 0)`,
            // `baml.Array.generate(...)`): statics call directly, and the
            // UFCS spelling of an instance method takes the receiver as
            // its written first argument - either way the declared
            // parameter list matches the written arguments (no bound
            // receiver). Class generics have no receiver to pin them, so
            // they instantiate fresh alongside the method's own.
            if segments.len() >= 2 {
                let (prefix, member) = segments.split_at(segments.len() - 1);
                if let Some(fn_ty) = self.class_static_value(
                    head,
                    prefix,
                    &member[0],
                    OwnArgs::Call(call),
                    call,
                    Some(callee),
                ) {
                    self.result.type_of_expr.insert(callee, fn_ty.clone());
                    return (fn_ty, false);
                }
            }
        }
        // A bound method callee, in either AST spelling: `expr.name(..)`
        // parses as MemberAccess, `local.name(..)` as a multi-segment Path
        // (the AST cannot split paths before name resolution).
        match &body.exprs[callee] {
            Expr::MemberAccess { base, member } => {
                let member = member.clone();
                // TYPE-qualified member spelling: when the receiver
                // carries written type args (`Box<int>.from_json(j)`),
                // lowering keeps the callee a MemberAccess and hoists
                // the `<int>` onto the CALL's type-arg channel
                // (BEP-039) - so this is the path ladder's static road
                // in member clothing. One ladder, two spellings.
                if let Expr::Path(segments) = &body.exprs[*base]
                    && !self.path_resolves_locally(*base)
                {
                    let base_expr = *base;
                    let segments = segments.clone();
                    let head = self.item_head(base_expr, &segments);
                    if let Some(fn_ty) = self.type_qualified_member_callee(
                        call, base_expr, head, &segments, &member, callee,
                    ) {
                        self.result.type_of_expr.insert(callee, fn_ty.clone());
                        return (fn_ty, false);
                    }
                }

                let receiver = self.infer_expr(body, *base, &Expectation::None);
                let (ty, bound, resolution) = self.member_callee(call, callee, &receiver, &member);
                self.result.type_of_expr.insert(callee, ty.clone());
                if let Some(resolution) = resolution {
                    self.write_member_resolution(callee, resolution);
                }
                return (ty, bound);
            }
            // `x?.method(..)`: the link peels the receiver's null (the
            // chain boundary re-unions it) and dispatches on the rest.
            Expr::OptionalMemberAccess { base, member } => {
                let member = member.clone();

                let receiver = self.infer_expr(body, *base, &Expectation::None);
                let nonnull = self.peel_chain_null(callee, &receiver);
                let (ty, bound, resolution) = self.member_callee(call, callee, &nonnull, &member);
                self.result.type_of_expr.insert(callee, ty.clone());
                if let Some(resolution) = resolution {
                    self.write_member_resolution(callee, resolution);
                }
                return (ty, bound);
            }
            Expr::Path(segments)
                if segments.len() >= 2
                    && (self.path_resolves_locally(callee)
                        || self
                            .template_param_heads(self.item_head(callee, segments), segments)) =>
            {
                let segments = segments.clone();
                let base_ty = if self.path_resolves_locally(callee) {
                    self.infer_path(callee)
                } else {
                    // Guard admitted a tagged-template body param root.
                    segments
                        .first()
                        .and_then(|root| self.template_param_ty(root))
                        .unwrap_or_else(Ty::error)
                };
                // Intermediate segments walk the ladder; the FINAL member
                // resolves as the callee, and its step completes the
                // recorded path.
                let (receiver, mut members) = self.walk_path_members(
                    callee,
                    base_ty.clone(),
                    &segments[1..segments.len() - 1],
                );
                let member = segments.last().expect("checked len");
                let (ty, bound, resolution) = self.member_callee(call, callee, &receiver, member);
                self.result.type_of_expr.insert(callee, ty.clone());
                members.push(ResolvedPathSegment {
                    ty: ty.clone(),
                    resolution,
                });
                self.write_resolved_path(callee, PathBase::Local, base_ty, members);
                return (ty, bound);
            }
            // A method called on a global (`G.m(..)`, `root.ns.G.field.m(..)`):
            // the same road as a local receiver, so the call site's turbofish
            // and arguments instantiate the method. Typing the callee as a
            // bound-method VALUE instead would demand a generic method be
            // specialized before the call could supply its type arguments.
            Expr::Path(segments) if segments.len() >= 2 => {
                let segments = segments.clone();
                let (receiver_segments, member) = segments.split_at(segments.len() - 1);
                let head = self.item_head(callee, &segments);
                if let Some((base, base_ty)) = self.value_base(head, receiver_segments) {
                    // A global whose type depends on itself is still recorded:
                    // the reference is an edge the initialization-order
                    // analysis must see.
                    let base_ty = base_ty.unwrap_or_else(Ty::error);
                    let (receiver, mut members) = self.walk_path_members(
                        callee,
                        base_ty.clone(),
                        &receiver_segments[base.written_segments()..],
                    );
                    let (ty, bound, resolution) =
                        self.member_callee(call, callee, &receiver, &member[0]);
                    self.result.type_of_expr.insert(callee, ty.clone());
                    members.push(ResolvedPathSegment {
                        ty: ty.clone(),
                        resolution,
                    });
                    self.write_resolved_path(callee, base, base_ty, members);
                    return (ty, bound);
                }
            }
            _ => {}
        }
        (self.infer_expr(body, callee, &Expectation::None), false)
    }

    /// `receiver.member` in callee position: a method (instantiated - the
    /// receiver pins the class generics, the call site's turbofish or
    /// fresh variables fill the method's own; bound iff it takes `self`),
    /// or a field holding a function value.
    pub(super) fn member_callee(
        &mut self,
        call: ExprId,
        // The member-access expression itself - the E0121/E0122 anchor
        // (rustc anchors ambiguity at the method segment, not the whole
        // call with its arguments).
        member_expr: ExprId,
        receiver: &Ty,
        member: &baml_type::Name,
    ) -> (Ty, bool, Option<MemberResolution<'db, Ty>>) {
        let resolved = self.structurally_resolve(receiver);
        let candidate =
            crate::method_resolution::lookup_method(self.db, &self.facts, &resolved, member);
        if member.as_str().parse::<u32>().is_ok() {
            self.report_error(member_expr, TirTypeError::FunctionFieldNeedsParens);
            return (Ty::error(), false, None);
        }
        // Callee position on a UNION: the member resolves through the
        // single interface every arm shares (TIR's rule - the union as
        // the intersection existential), `Self` bound to the union.
        if let InferTy::Union(union_members) = resolved.kind() {
            let union_members = union_members.to_vec();
            match crate::method_resolution::lookup_union_member(
                self.db,
                self.viewer(),
                &self.facts,
                &resolved,
                &union_members,
                member,
            ) {
                crate::method_resolution::UnionMemberLookup::Found(interface_member) => {
                    // A union receiver is ERASED: a `self`-less member has
                    // no value-derived dispatch key, exactly as through an
                    // existential — same rejection as the value road's.
                    if self.reject_selfless_instance_member(&interface_member, member, member_expr)
                    {
                        return (Ty::error(), false, None);
                    }
                    let resolution = self.declarer_resolution(
                        &interface_member.declarer,
                        member,
                        Receiver::Bound,
                    );
                    let (ty, bound) = self.interface_member_callee(interface_member, call, true);
                    return (ty, bound, resolution);
                }
                crate::method_resolution::UnionMemberLookup::AssociatedTypeConflict {
                    is_method,
                    types,
                } => {
                    if !self.suppressed(Suppress::MemberProbe) {
                        self.report(PendingDiag::UnionAssociatedTypeConflict {
                            expr: member_expr,
                            base: resolved.clone(),
                            member: member.clone(),
                            is_method,
                            types,
                        });
                    }
                    return (Ty::error(), false, None);
                }
                crate::method_resolution::UnionMemberLookup::Ambiguous { sources, is_field } => {
                    if !self.suppressed(Suppress::MemberProbe) {
                        self.report(PendingDiag::AmbiguousMember {
                            expr: member_expr,
                            base: resolved.clone(),
                            member: member.clone(),
                            sources,
                            is_field,
                            includes_inherent: false,
                        });
                    }
                    return (Ty::error(), false, None);
                }
                crate::method_resolution::UnionMemberLookup::SelfRestricted {
                    interface,
                    position,
                } => {
                    if !self.suppressed(Suppress::MemberProbe) {
                        self.report(PendingDiag::SelfRestrictedMember {
                            expr: member_expr,
                            interface,
                            member: member.clone(),
                            position,
                        });
                    }
                    return (Ty::error(), false, None);
                }
                crate::method_resolution::UnionMemberLookup::NoCommonInterface => {}
            }
        }
        // An own method does not arbitrate an interface clash: two
        // implemented interfaces declaring `member` still make the
        // unqualified access ambiguous (E0121), own method or not.
        if candidate.is_some()
            && let Some((sources, is_field, includes_inherent)) =
                crate::method_resolution::concrete_member_ambiguity(
                    self.db,
                    self.viewer(),
                    &self.facts,
                    &resolved,
                    member,
                )
        {
            if !self.suppressed(Suppress::MemberProbe) {
                self.report(PendingDiag::AmbiguousMember {
                    expr: member_expr,
                    base: resolved.clone(),
                    member: member.clone(),
                    sources,
                    is_field,
                    includes_inherent,
                });
            }
            return (Ty::error(), false, None);
        }
        let Some(candidate) = candidate else {
            // Interface members (I3): existential and bounded-var
            // receivers dispatch virtually; methods bind their receiver.
            // A receiver still CARRYING inference variables probes the
            // impls by unification instead (r-a's snapshot probe; the
            // ground registry fails safe on such types).
            match crate::method_resolution::lookup_interface_member(
                self.db,
                self.viewer(),
                &self.facts,
                &resolved,
                member,
            ) {
                crate::method_resolution::InterfaceMemberLookup::Found(interface_member) => {
                    if self.reject_selfless_instance_member(&interface_member, member, member_expr)
                    {
                        return (Ty::error(), false, None);
                    }
                    let resolution = self.declarer_resolution(
                        &interface_member.declarer,
                        member,
                        Receiver::Bound,
                    );
                    let (ty, bound) = self.interface_member_callee(interface_member, call, true);
                    return (ty, bound, resolution);
                }
                crate::method_resolution::InterfaceMemberLookup::Ambiguous {
                    sources,
                    is_field,
                } => {
                    if !self.suppressed(Suppress::MemberProbe) {
                        self.report(PendingDiag::AmbiguousMember {
                            expr: member_expr,
                            base: resolved.clone(),
                            member: member.clone(),
                            sources,
                            is_field,
                            includes_inherent: false,
                        });
                    }
                    return (Ty::error(), false, None);
                }
                crate::method_resolution::InterfaceMemberLookup::FieldRequiresProjection {
                    interface,
                } => {
                    if !self.suppressed(Suppress::MemberProbe) {
                        self.report(PendingDiag::FieldRequiresProjection {
                            expr: member_expr,
                            base: resolved.clone(),
                            member: member.clone(),
                            interface,
                        });
                    }
                    // Reported above: `Error` taints the expression so the
                    // missing view is not restated as a type mismatch.
                    return (Ty::error(), false, None);
                }
                crate::method_resolution::InterfaceMemberLookup::SelfRestricted {
                    interface,
                    position,
                } => {
                    if !self.suppressed(Suppress::MemberProbe) {
                        self.report(PendingDiag::SelfRestrictedMember {
                            expr: member_expr,
                            interface,
                            member: member.clone(),
                            position,
                        });
                    }
                    return (Ty::error(), false, None);
                }
                crate::method_resolution::InterfaceMemberLookup::NotFound => {}
            }
            // The var-carrying probe resolves through an impl candidate
            // whose block loc `ImplFacts` does not carry yet, so its
            // declarer would mislabel concrete dispatch as virtual -
            // no recorded entry rather than a wrong one (S16 follow-up:
            // thread the block loc through `ImplFacts`).
            if resolved.has_infer()
                && let Some(interface_member) = self.probe_impl_member(&resolved, member, call)
            {
                // This fallback intentionally omits recording a member resolution
                // (see above), so check the explicit-cleanup ban here before
                // returning `None`.
                if !self.suppressed(Suppress::MemberProbe)
                    && self
                        .declarer_resolution(&interface_member.declarer, member, Receiver::Bound)
                        .is_some_and(|res| is_cleanup_method_resolution(self.db, &res))
                {
                    self.report_error(member_expr, TirTypeError::ExplicitCleanupCall);
                }
                let (ty, bound) = self.interface_member_callee(interface_member, call, true);
                return (ty, bound, None);
            }
            let (field, field_resolution) = self.with_suppressed(Suppress::MemberProbe, |this| {
                this.field_access_resolved(call, &resolved, member)
            });
            if matches!(
                field_resolution,
                Some(
                    MemberResolution::Field { .. } | MemberResolution::InterfaceVirtualField { .. }
                )
            ) {
                self.report_error(member_expr, TirTypeError::FunctionFieldNeedsParens);
                return (Ty::error(), false, None);
            }
            // Every tier exhausted: the COMMITTED member failure reports
            // here (probes above stayed silent). A union base says "no
            // common interface" - each arm may well declare `member` via
            // different interfaces, so the bare "no member" would mislead.
            if field.has_error() && !self.suppressed(Suppress::MemberProbe) && !resolved.has_error()
            {
                if resolved.has_infer() {
                    // Not a cascade: nothing failed, the receiver is just
                    // not inferred yet. The call is already typed `Error`
                    // with no member recorded, so a later solve cannot
                    // repair it - report rather than reach lowering.
                    self.table.taint_vars_in(&resolved);
                    self.report_error(
                        member_expr,
                        TirTypeError::ReceiverTypeMustBeKnown {
                            member: member.clone(),
                        },
                    );
                } else if matches!(resolved.kind(), InferTy::Union(..)) {
                    self.report(PendingDiag::UnionNoCommonInterface {
                        expr: call,
                        base: resolved.clone(),
                        member: member.clone(),
                    });
                } else {
                    self.report(PendingDiag::UnresolvedMember {
                        expr: call,
                        base: resolved.clone(),
                        member: member.clone(),
                    });
                }
            }
            return (field, false, field_resolution);
        };
        let crate::method_resolution::MethodCandidate { method, class_args } = candidate;
        if self.reject_selfless_inherent_method(method, member, member_expr) {
            return (Ty::error(), false, None);
        }
        let own_params = callable_signature(self.db, method).generic_params.clone();
        let method_name = callable_display_name(self.db, method).clone();
        let class_count = class_args.len();
        let mut instantiation = class_args;
        let position = if self.is_reflect_package_function_lookup(method) {
            crate::lower::TypePosition::ExtractionContract
        } else {
            crate::lower::TypePosition::Existential
        };
        instantiation.extend(self.instantiation_args_at(
            call,
            &own_params,
            Some(&method_name),
            position,
        ));
        let instantiation = self.write_call_type_args(call, &instantiation, class_count);
        self.register_callable_instantiation(method, &instantiation, call);
        let fn_ty = instantiate_callable_signature(self.db, method, &instantiation);
        let bound = callable_takes_self(self.db, method);
        let resolution = MemberResolution::Method {
            callee: MethodCallee::Inherent(method),
            receiver: if bound {
                Receiver::Bound
            } else {
                Receiver::Unbound
            },
        };
        (fn_ty, bound, Some(resolution))
    }

    /// The `default` receiver's meaning inside an `implements` block:
    /// the block's target interface (its written args and associated
    /// bindings lowered in the owner's frame) plus the IMPLEMENTOR as
    /// `Self`, off the uniform [`impl_self_ty`](crate::lower::impl_self_ty)
    /// surface. `None` anywhere else; the caller falls back to ordinary
    /// resolution.
    pub(super) fn default_receiver_target(&mut self) -> Option<(InferInterface, Ty)> {
        let function = self.owner_function()?;
        let target =
            baml_compiler2_hir::item_data::method_interface_target(self.db, function).as_ref()?;
        let target_ty = self.lower.lower_type_ref_at(
            &target.type_refs,
            target.target,
            crate::lower::TypePosition::ConstraintHead,
        );
        let target_interned = crate::impls::interned_ty(&crate::lower::reject_holes(&target_ty));
        let InferTy::Interface(name, args, pins) = target_interned.kind() else {
            return None;
        };
        let self_ty = match baml_compiler2_hir::item_data::method_owner(self.db, function) {
            Some(baml_compiler2_hir::item_data::MethodOwner::Impl(impl_loc)) => {
                crate::impls::interned_ty(&crate::lower::impl_self_ty(self.db, impl_loc))
            }
            // A recorded interface target pairs with an Impl owner —
            // class-owned methods never carry one, and interface default
            // bodies have no target.
            _ => return None,
        };
        Some((
            InferInterface::new(name.clone(), args.clone(), pins.clone()),
            self_ty,
        ))
    }

    /// `default.member` - delegation to the interface's DEFAULT
    /// implementation (Java's `I.super.m()`): resolved on the enclosing
    /// implements block's interface with `Self` = the implementor,
    /// restricted to DEFAULT-BODIED members (a required signature has
    /// no body to delegate to).
    pub(super) fn default_member(
        &mut self,
        member: &baml_type::Name,
    ) -> Option<crate::method_resolution::InterfaceMember<'db>> {
        let (target, self_ty) = self.default_receiver_target()?;
        // BUG: only a SOURCE interface's default is reachable here. An impl
        // of a MOUNTED interface cannot delegate to that interface's default
        // body (`default.m()` reports E0003, unresolved name), although the
        // exported row carries the method and the runtime loader binds a
        // mounted default body (`DeclPath::InterfaceBody(BodyKey::Default)`
        // at the mount's dependency slot) — resolve the member from the row.
        let Some(baml_compiler2_hir::contributions::Definition::Interface(interface)) =
            self.facts.definition_of(&target.name)
        else {
            return None;
        };
        // The interface side must give the member MEANING: a declared
        // field (contract state, read through the interface view) or a
        // default-bodied method (delegation). Bodyless required methods
        // have nothing to delegate to.
        let data = baml_compiler2_hir::item_data::interface_data(self.db, interface);
        let provided = data.fields.iter().any(|field| field.name == *member)
            || data.methods.iter().any(|&method| {
                baml_compiler2_hir::item_data::function_has_body(self.db, method)
                    && baml_compiler2_hir::item_data::function_data(self.db, method).name == *member
            });
        if !provided {
            return None;
        }
        crate::method_resolution::member_on_interface(
            self.db,
            &self.facts,
            &target,
            &self_ty,
            member,
            false,
        )
    }

    /// An interface member in CALLEE position: a default method's OWN
    /// generics fill from the call site (turbofish or fresh vars) on
    /// top of the receiver-pinned interface prefix - the same
    /// owner-prefix + own-suffix instantiation the class-method path
    /// performs. Shared by the ground interface road and the probe.
    pub(super) fn interface_member_callee(
        &mut self,
        interface_member: crate::method_resolution::InterfaceMember<'db>,
        call: ExprId,
        bind_self: bool,
    ) -> (Ty, bool) {
        if !interface_member.is_method {
            self.report_error(call, TirTypeError::FunctionFieldNeedsParens);
            return (Ty::error(), false);
        }
        // A `self`-LESS method binds no receiver whatever the spelling: the
        // receiver named where to find the member, it is not an argument.
        let bound = interface_member.is_method
            && bind_self
            && self.interface_member_takes_self(&interface_member);
        if let Some(crate::method_resolution::PendingOwnGenerics {
            callable,
            prefix,
            arms,
        }) = interface_member.pending_own
        {
            let own_params = callable_signature(self.db, callable).generic_params.clone();
            let method_name = callable_display_name(self.db, callable).clone();
            let own_offset = prefix.len();
            let mut instantiation = prefix;
            instantiation.extend(self.instantiation_args_at(
                call,
                &own_params,
                Some(&method_name),
                crate::lower::TypePosition::Existential,
            ));
            let instantiation = self.write_call_type_args(call, &instantiation, own_offset);
            self.register_callable_instantiation(callable, &instantiation, call);
            return (
                crate::method_resolution::instantiate_member_signature(
                    self.db,
                    &self.facts,
                    callable,
                    &instantiation,
                    arms.as_deref(),
                ),
                bound,
            );
        }
        // A matched impl's method with no generics of its own still runs in
        // the impl's frame, and the plan carries every statically resolved
        // callee's whole frame: the impl's bindings are its owner prefix.
        if let crate::method_resolution::MemberDeclarer::ImplMethod {
            frame_type_args, ..
        } = &interface_member.declarer
        {
            let frame_type_args = frame_type_args.clone();
            self.write_call_type_args(call, &frame_type_args, frame_type_args.len());
        } else if matches!(
            &interface_member.declarer,
            crate::method_resolution::MemberDeclarer::VirtualMethod {
                method: DeclRef::External(_),
                ..
            }
        ) {
            // A served callee's call keeps a plan entry even without
            // instantiation data (MIR reads the entry's presence).
            self.result.call_plans.entry(call).or_default();
        }
        (interface_member.ty, bound)
    }

    /// Generic methods follow the same realization rule as free functions:
    /// a bare value needs either explicit type arguments or enough contextual
    /// function type information to determine them. Direct method calls do not
    /// reach this path (their call site owns inference), and `GenericApply`
    /// already carries an explicit specialization.
    pub(super) fn report_unspecialized_generic_method_value(
        &mut self,
        body: &ExprBody,
        expr: ExprId,
        expected: &Expectation,
        inferred: &Ty,
    ) {
        if matches!(body.exprs[expr], Expr::GenericApply { .. }) {
            return;
        }
        let Some(resolution) = self.result.member_resolutions.get(&expr).cloned() else {
            return;
        };
        let reference = body.display_expr(expr);
        let had_context =
            expected.only_has_type().is_some() || self.suppressed(Suppress::OptionalCallee);
        let callable = match &resolution {
            MemberResolution::Method { callee, receiver } => callee
                .callable(self.db)
                .map(|func| (func, *receiver == Receiver::Bound)),
            MemberResolution::Field { .. }
            | MemberResolution::Variant { .. }
            | MemberResolution::Free { .. }
            | MemberResolution::InterfaceVirtualField { .. } => None,
        };
        let Some((method, receiver_is_bound)) = callable else {
            return;
        };
        let user_params = callable_user_generic_params(self.db, method);
        if user_params.is_empty() {
            return;
        }
        let generic_params = user_params
            .iter()
            .map(|(param, _)| param.name().clone())
            .collect();
        let specialization_example_is_safe =
            user_params.iter().all(|(_, bounds)| bounds.is_empty());
        let user_param_tys: Vec<baml_type::ParamTy> =
            user_params.into_iter().map(|(param, _)| param).collect();
        let signature = callable_signature(self.db, method);
        let throws = callable_throws_of(self.db, method);
        let has_phantom_param = user_param_tys
            .iter()
            .any(|param| !signature_mentions_param(signature, throws, param));
        let specialization_syntax_available = matches!(body.exprs[expr], Expr::Path(_));
        // The value's type, and its recorded instantiation of the user
        // parameters: a phantom parameter appears in no part of the type.
        let mut inference_evidence = vec![inferred.clone()];
        if let Some(plan) = self.result.call_plans.get(&expr) {
            inference_evidence.extend(
                user_param_tys
                    .iter()
                    .filter_map(|param| plan.type_args.get(param.index() as usize).cloned()),
            );
        }
        self.report(PendingDiag::GenericFunctionValueNotSpecialized {
            expr,
            name: callable_display_name(self.db, method).clone(),
            reference,
            inference_evidence,
            specialization_args: None,
            unconditional: !had_context || has_phantom_param,
            had_expected_type: had_context,
            generic_params,
            binding_name: initializer_binding_name(body, expr),
            function_shape: (!has_phantom_param)
                .then(|| {
                    generic_function_value_shape(
                        &self.viewpoint(),
                        self.db,
                        method,
                        &user_param_tys,
                        receiver_is_bound,
                        false,
                    )
                })
                .flatten(),
            annotation_ty: (specialization_example_is_safe && !has_phantom_param)
                .then(|| inferred.clone()),
            specialization_example_is_safe,
            specialization_syntax_available,
        });
    }
}
