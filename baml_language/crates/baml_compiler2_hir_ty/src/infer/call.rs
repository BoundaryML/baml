//! Calls: callee resolution and argument checking.

use super::{
    DeclRef, Expectation, Expr, ExprBody, ExprId, InferTy, InferenceContext, Literal,
    MemberResolution, Name, OwnArgs, ParamBinding, PathBase, PathHead, PendingDiag, Receiver,
    ResolvedPathSegment, Suppress, TirTypeError, Ty, callable_display_name, callable_signature,
    callable_throws_of, callable_user_generic_params, extern_function_row, external_target_path,
    generic_function_value_shape, initializer_binding_name, instantiate_callable_signature,
    signature_mentions_param, syntactic_union,
};
use crate::{
    call_args::{CallArgIssue, CallParamSpec, match_call_args},
    callable::lang_function,
};

impl InferenceContext<'_> {
    /// The type of a call: its callee's return type, after checking the arguments.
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
        let regex_new = lang_function(self.db, baml_base::LangPackage::Baml, &["regex"], "new");
        if !matches!(
            self.result.callee_resolution(callee),
            Some(MemberResolution::Free { func }) if regex_new == Some(*func)
        ) {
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
        // A builtin has no symbol a source-less consumer may link, except in
        // the stdlib this compiler built. The package is the one the row's
        // ADDRESS lives in.
        if extern_function_row(self.db, function)
            .builtin_kind
            .is_some()
            && !baml_compiler2_hir::package::is_precompiled_stdlib(
                self.db,
                function.package(self.db),
            )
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
        let type_view = self
            .lang_decl(baml_base::LangPackage::Reflect, &[], "TypeView")
            .map_or_else(Ty::error, |view| {
                Ty::intern(InferTy::Interface(view, Box::new([]), Box::new([])))
            });
        let expected = Ty::intern(InferTy::Union(Box::new([
            Ty::intern(InferTy::Type),
            type_view,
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
        let args = &*self.check_trace_args(body, call, callee, args);
        // The call is a STRUCTURE demand on the callee (rustc's
        // `check_call` structurally resolves before matching
        // callability): `inc2` holding a still-unsolved `?T` bounded
        // by a function type forces here, exactly as a method
        // receiver would.
        let callee_fn_ty = self.structurally_resolve(callee_fn_ty);
        if let InferTy::Interface(head, _, pins) = callee_fn_ty.kind()
            && let Some(cap) = baml_type::normalize::function_interface_kind_decl(self.lang(), head)
        {
            for arg in args {
                self.infer_expr(body, arg.expr, &Expectation::None);
                if arg.mode == baml_compiler2_ast::PassMode::Mut
                    && let Some(binding) = self.narrowable_binding(body, arg.expr)
                {
                    self.flow.remove(&binding);
                }
            }
            if cap == baml_type::normalize::FunctionInterfaceKind::Any {
                self.report_error(call, TirTypeError::CallAnyFunctionDirectly);
                return Ty::error();
            }
            let unknown = Ty::intern(InferTy::Unknown);
            let returns_ty = pins
                .iter()
                .find_map(|(name, ty)| (name.as_str() == "Returns").then(|| ty.clone()))
                .unwrap_or_else(|| unknown.clone());
            let throws_ty = pins
                .iter()
                .find_map(|(name, ty)| (name.as_str() == "Throws").then(|| ty.clone()))
                .unwrap_or(unknown);
            // Direct dynamic calls check arity, parameter marks, and types at
            // runtime and throw `reflect.InvalidArgumentError` on mismatch.
            let throws_ty = if let Some(invalid_arg_err) = self
                .lang_decl(baml_base::LangPackage::Reflect, &[], "InvalidArgumentError")
                .filter(|decl| {
                    matches!(
                        self.facts.definition_of(decl),
                        Some(baml_compiler2_hir::contributions::Definition::Class(_))
                    ) || crate::extern_loc::mounted_class_loc(self.db, decl).is_some()
                }) {
                let err_ty = crate::lower::class_ty(self.lang(), invalid_arg_err, Vec::new());
                self.union_of(&[throws_ty, err_ty])
            } else {
                throws_ty
            };
            self.record_throw(callee, &throws_ty);
            return returns_ty;
        }
        let InferTy::Function {
            params,
            ret,
            throws,
            ..
        } = callee_fn_ty.kind()
        else {
            self.report_not_callable(callee, &callee_fn_ty);
            for arg in args {
                self.infer_expr(body, arg.expr, &Expectation::None);
            }
            return Ty::error();
        };
        // An `unknown` effect is worth explaining if a closed clause later
        // refuses it (E0096). The violation reports at the callee, or at the
        // call when an enclosing `catch` re-records what its arms left.
        if matches!(throws.kind(), InferTy::Unknown)
            && let Some(param) = self.unknown_throws_param_of_callee(callee)
        {
            if param.callee.is_none() {
                self.own_unknown_param_callees
                    .insert(callee, param.param.clone());
            }
            self.unknown_throws_params.insert(callee, param.clone());
            self.unknown_throws_params.insert(call, param);
        }
        self.record_throw(callee, throws);
        // A bound method call: the receiver already fills the `self` slot,
        // so written arguments match against the remaining parameters.
        let mut mutated_bindings: Vec<baml_compiler2_hir::semantic_index::BindingId> = Vec::new();
        if bound_receiver
            && params
                .first()
                .is_some_and(|p| p.ownership == baml_type::ParamOwnership::Mut)
            && let Some(binding) = self.bound_receiver_narrowable_binding(body, callee)
        {
            mutated_bindings.push(binding);
        }
        let params = params
            .get(usize::from(bound_receiver)..)
            .unwrap_or_default();
        let param_specs: Vec<CallParamSpec<'_>> = params
            .iter()
            .map(|param| CallParamSpec {
                name: param.name.as_ref(),
                mode: param.mode,
            })
            .collect();
        let matched = match_call_args(args, &param_specs);
        // Lambdas go second, so their signatures are deduced from parameter
        // types the other arguments have already resolved.
        for lambda_pass in [false, true] {
            for (arg, param_index) in args.iter().zip(&matched.checked_against) {
                if matches!(body.exprs[arg.expr], Expr::Lambda(_)) != lambda_pass {
                    continue;
                }
                match param_index {
                    Some(index) => {
                        let param = &params[*index];
                        if param.ownership == baml_type::ParamOwnership::Mut
                            && is_place_expr(body, arg.expr)
                        {
                            // Check a `mut` place argument against its declared
                            // storage type (never a flow-narrowed overlay), then
                            // invalidate its narrowing after the call mutates it.
                            let narrowable = self.narrowable_binding(body, arg.expr);
                            let saved_narrowing = narrowable.and_then(|b| self.flow.remove(&b));
                            let arg_ty = self.infer_expr_with_hint(body, arg.expr, Some(&param.ty));
                            if let (Some(b), Some(prev)) = (narrowable, saved_narrowing) {
                                self.flow.insert(b, prev);
                            }
                            if let Some(b) = narrowable {
                                mutated_bindings.push(b);
                            }
                            self.check_mut_borrow_exact(
                                arg.expr,
                                Some(arg.expr),
                                &arg_ty,
                                &param.ty,
                                crate::diagnostics::MutBorrowSite::Param,
                            );
                        } else {
                            self.check_expr(body, arg.expr, &param.ty);
                        }
                    }
                    None => {
                        self.infer_expr(body, arg.expr, &Expectation::None);
                    }
                }
            }
        }
        for binding in mutated_bindings {
            self.flow.remove(&binding);
        }
        if !matched.arity_issues.is_empty() {
            self.report_call_arg_issues(call, matched.arity_issues);
            // The arity report owns every class the parameters carry:
            // a slot only a missing argument would have determined is
            // its cascade, not a "cannot infer" of its own.
            for param in params {
                self.table.taint_vars_in(&param.ty);
            }
        }
        self.report_call_arg_issues(call, matched.form_issues);
        let bindings = params
            .iter()
            .zip(matched.slots)
            .enumerate()
            .filter_map(|(param_index, (param, slot))| match (slot, param.mode) {
                (Some(arg), _) => Some(ParamBinding::Provided { param_index, arg }),
                (None, baml_type::FunctionParamMode::Optional) => {
                    param
                        .name
                        .clone()
                        .map(|param_name| ParamBinding::OmittedDefault {
                            param_index,
                            param_name,
                        })
                }
                (None, baml_type::FunctionParamMode::Required) => None,
            })
            .collect();
        let plan = self.result.call_plans.entry(call).or_default();
        plan.argument_layout =
            baml_type::CallLayout::from_modes(params.iter().map(|p| (p.name.clone(), p.mode)));
        plan.bindings = bindings;
        ret.clone()
    }

    /// Checks the reserved `$trace` argument, which any call accepts and no
    /// parameter receives, and returns the arguments left for the callee.
    fn check_trace_args<'a>(
        &mut self,
        body: &ExprBody,
        call: ExprId,
        callee: ExprId,
        args: &'a [baml_compiler2_ast::CallArg],
    ) -> std::borrow::Cow<'a, [baml_compiler2_ast::CallArg]> {
        let is_trace = |arg: &baml_compiler2_ast::CallArg| {
            arg.label
                .as_ref()
                .is_some_and(|label| label.as_str() == "$trace")
        };
        let Some(first) = args.iter().position(is_trace) else {
            return args.into();
        };
        let expected = syntactic_union(&["Options", "ReservedSpan"].map(|name| {
            self.lang_decl(baml_base::LangPackage::Trace, &[], name)
                .map_or_else(Ty::error, |decl| {
                    crate::lower::class_ty(self.lang(), decl, Vec::new())
                })
        }));
        let mut ordinary_args = args[..first].to_vec();
        for (index, arg) in args.iter().enumerate().skip(first) {
            if is_trace(arg) {
                if index > first {
                    let name = Name::new("$trace");
                    self.report_error(arg.expr, TirTypeError::DuplicateNamedArgument { name });
                }
                self.check_expr(body, arg.expr, &expected);
            } else {
                if arg.label.is_none() {
                    self.report_error(arg.expr, TirTypeError::PositionalArgumentAfterNamed);
                }
                ordinary_args.push(arg.clone());
            }
        }
        let unsupported = self
            .result
            .callee_resolution(callee)
            .and_then(|resolution| resolution.callable(self.db))
            .is_some_and(|callable| callable_signature(self.db, callable).builtin_kind.is_some());
        if unsupported {
            self.report_error(call, TirTypeError::TraceUnsupportedCall);
        }
        ordinary_args.into()
    }

    /// Reports a callee that is provably not a function. One still carrying
    /// errors or inference vars is a cascade, not a second finding - EXCEPT a
    /// union whose error members are mere recovery arms: the concrete
    /// remainder (`int` of `int | <unresolved>`) is still provably not
    /// callable (E0006). `unknown` is no cascade: a value typed by the top
    /// type is not callable, and this diagnostic says so.
    fn report_not_callable(&mut self, callee: ExprId, callee_ty: &Ty) {
        let ty = if !callee_ty.has_error() && !callee_ty.has_infer() {
            callee_ty.clone()
        } else if let InferTy::Union(members) = callee_ty.kind() {
            let clean: Vec<Ty> = members
                .iter()
                .filter(|member| !member.has_error())
                .cloned()
                .collect();
            let maybe_callable = |member: &Ty| {
                member.has_infer()
                    || matches!(member.kind(), InferTy::Function { .. } | InferTy::Unknown)
            };
            if clean.is_empty() || clean.iter().any(maybe_callable) {
                return;
            }
            syntactic_union(&clean)
        } else {
            return;
        };
        self.report(PendingDiag::NotCallable { expr: callee, ty });
    }

    /// Reports argument-matching issues at `call`, or at the argument for the
    /// ones about how a single argument was written. An unknown label reports
    /// at the call.
    fn report_call_arg_issues(&mut self, call: ExprId, issues: Vec<CallArgIssue>) {
        for issue in issues {
            let at_call = matches!(issue, CallArgIssue::UnknownNamedArg { .. });
            let (arg, error) = issue.into_error();
            let at = arg.filter(|_| !at_call).unwrap_or(call);
            self.report_error(at, error);
        }
    }

    /// The callee's (instantiated) function type, plus whether its first
    /// parameter is already bound to a receiver (`xs.push(1)` checks `1`
    /// against `item`, not `self`).
    ///
    /// Everything that names a function instantiates here, because it reads the
    /// CALL site's turbofish, which a bare value does not have. Any other
    /// callee is whatever the expression infers to.
    pub(super) fn infer_callee(
        &mut self,
        body: &ExprBody,
        call: ExprId,
        callee: ExprId,
    ) -> (Ty, bool) {
        let named = match &body.exprs[callee] {
            // `(Box as Sized).pick(a, b)`: `self` stays the written first
            // argument, the UFCS shape.
            Expr::QualifiedPath { member, .. } => {
                let own = OwnArgs::Call(call, 0);
                Some((self.qualified_path_value(callee, member, own), false))
            }
            Expr::Path(segments) => self.path_callee(call, callee, segments),
            Expr::MemberAccess { base, member } => {
                // A type qualifier carrying written arguments
                // (`Box<int>.from_json(j)`) keeps the callee a MemberAccess and
                // hoists the `<int>` onto the CALL's type arguments (BEP-039).
                let qualified = match &body.exprs[*base] {
                    Expr::Path(segments) if !self.path_resolves_locally(*base) => {
                        let head = self.item_head(*base, segments);
                        self.type_qualified_member_callee(call, head, segments, member, callee)
                    }
                    _ => None,
                };
                Some(match qualified {
                    Some(fn_ty) => (fn_ty, false),
                    None => {
                        let receiver = self.infer_expr(body, *base, &Expectation::None);
                        (self.method_callee(call, callee, &receiver, member), true)
                    }
                })
            }
            // `x?.method(..)`: the link peels the receiver's null (the
            // chain boundary re-unions it) and dispatches on the rest.
            Expr::OptionalMemberAccess { base, member } => {
                let receiver = self.infer_expr(body, *base, &Expectation::None);
                let nonnull = self.peel_chain_null(callee, &receiver);
                Some((self.method_callee(call, callee, &nonnull, member), true))
            }
            _ => None,
        };
        match named {
            Some((ty, bound)) => {
                self.result.type_of_expr.insert(callee, ty.clone());
                (ty, bound)
            }
            None => (self.infer_expr(body, callee, &Expectation::None), false),
        }
    }

    /// `receiver.member(..)`, recording the member's resolution.
    fn method_callee(&mut self, call: ExprId, callee: ExprId, receiver: &Ty, member: &Name) -> Ty {
        let (ty, resolution) = self.member_callee(call, callee, receiver, member);
        if let Some(resolution) = resolution {
            self.write_member_resolution(callee, resolution);
        }
        ty
    }

    /// A path in callee position: an item it names, else a method called on
    /// the value it starts with. `None` when it is neither.
    fn path_callee(
        &mut self,
        call: ExprId,
        callee: ExprId,
        segments: &[Name],
    ) -> Option<(Ty, bool)> {
        let own = OwnArgs::Call(call, 0);
        let local = self.path_resolves_locally(callee);
        if local && segments.len() == 1 {
            return None;
        }
        let head = self.item_head(callee, segments);
        // `qualifier.member` as a member of a type, or `receiver.member` as
        // one of a value.
        let qualified = segments
            .split_last()
            .filter(|(_, qualifier)| !qualifier.is_empty());
        let names_item = !local || self.qualified_path_root_is_top_level_let(segments);
        // `IqDescribable.describe(t)`: `Self`'s implements-bound becomes an
        // obligation the argument discharges.
        if names_item
            && let Some((member, qualifier)) = qualified
            && let Some(fn_ty) =
                self.interface_static_value(head, qualifier, member, own, call, callee)
        {
            return Some((fn_ty, false));
        }
        // `default.m(..)` inside an `implements` block delegates to the
        // interface's default implementation: a scoped receiver like `self`,
        // never the value namespace. A local named `default` shadows it.
        if !local
            && let [root, member] = segments
            && root.as_str() == "default"
            && let Some((self_ty, found)) = self.default_member(member)
        {
            let resolution = found.resolution.clone();
            let ty = self.interface_member_callee(found, callee, call);
            let step = ResolvedPathSegment {
                ty: ty.clone(),
                resolution: Some(resolution),
            };
            self.write_resolved_path(callee, PathBase::Local, self_ty, vec![step]);
            return Some((ty, true));
        }
        let template_param = self.template_param_head_ty(head, segments);
        if names_item && template_param.is_none() {
            // A type parameter or scoped `type` binding at the head shadows
            // every item, as in Rust: the path names no package's function,
            // so the head is read as a plain name below.
            let head = if self.scoped_type_param_heads(head, segments) {
                PathHead::Plain
            } else {
                head
            };
            if let Some(func) = self.resolved_function(head, segments) {
                let instantiation = self.instantiate_named(func, Vec::new(), call, Some(call));
                self.write_member_resolution(callee, MemberResolution::Free { func });
                let fn_ty = instantiate_callable_signature(self.db, func, &instantiation);
                return Some((fn_ty, false));
            }
            // `Array.filled(3, 0)`: a static, or the UFCS spelling of an
            // instance method, so the written arguments match the whole
            // parameter list. No receiver pins the class generics; they
            // instantiate fresh alongside the method's own.
            if let Some((member, qualifier)) = qualified
                && let Some(fn_ty) =
                    self.class_static_value(head, qualifier, member, own, call, callee)
            {
                return Some((fn_ty, false));
            }
        }
        // A method called on a value: a local, a tagged-template body
        // parameter, or a global. Typing the callee as a bound-method VALUE
        // instead would demand a generic method be specialized before the call
        // could supply its type arguments.
        let (member, receiver_path) = qualified?;
        let (base, base_ty) = if local {
            (PathBase::Local, self.infer_path(callee))
        } else if let Some(ty) = template_param {
            (PathBase::Local, ty)
        } else {
            // A global whose type depends on itself is still recorded: the
            // reference is an edge the initialization-order analysis must see.
            let (base, ty) = self.value_base(head, receiver_path)?;
            (base, ty.unwrap_or_else(Ty::error))
        };
        let (receiver, mut members) = self.walk_path_members(
            callee,
            base_ty.clone(),
            &receiver_path[base.written_segments()..],
        );
        let (ty, resolution) = self.member_callee(call, callee, &receiver, member);
        members.push(ResolvedPathSegment {
            ty: ty.clone(),
            resolution,
        });
        self.write_resolved_path(callee, base, base_ty, members);
        Some((ty, true))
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
        let Some(MemberResolution::Method { callee, receiver }) =
            self.result.member_resolutions.get(&expr)
        else {
            return;
        };
        let receiver_is_bound = *receiver == Receiver::Bound;
        let Some(method) = callee.callable(self.db) else {
            return;
        };
        let user_params = callable_user_generic_params(self.db, method);
        if user_params.is_empty() {
            return;
        }
        let reference = body.display_expr(expr);
        let had_context =
            expected.only_has_type().is_some() || self.suppressed(Suppress::OptionalCallee);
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
                        receiver_is_bound,
                    )
                })
                .flatten(),
            annotation_ty: (specialization_example_is_safe && !has_phantom_param)
                .then(|| inferred.clone()),
            specialization_example_is_safe,
            specialization_syntax_available,
        });
    }
    /// If `callee` is a bound method call whose receiver is a bare narrowable
    /// local binding (`x.m()`), returns that binding so a `mut self` call can
    /// invalidate stale flow narrowings on `x`.
    fn bound_receiver_narrowable_binding(
        &self,
        body: &ExprBody,
        callee: ExprId,
    ) -> Option<baml_compiler2_hir::semantic_index::BindingId> {
        use baml_compiler2_hir::semantic_index::PathResolution;
        let mut inner = callee;
        while let Expr::GenericApply { base, .. } = &body.exprs[inner] {
            inner = *base;
        }
        match &body.exprs[inner] {
            Expr::MemberAccess { base, .. } | Expr::OptionalMemberAccess { base, .. } => {
                self.narrowable_binding(body, *base)
            }
            Expr::Path(segments) if segments.len() == 2 => {
                match self.index.path_resolution(self.metadata_key(inner)?) {
                    Some(PathResolution::Local(binding)) => self.narrowable(binding),
                    _ => None,
                }
            }
            _ => None,
        }
    }
}

/// Whether `expr` names an existing storage location (a variable, field, or
/// index) rather than a fresh unnamed rvalue (such as a closure literal or
/// newly constructed value). Used to enforce invariant type matching for
/// `mut` parameters on place arguments while letting fresh closures adapt.
fn is_place_expr(body: &ExprBody, expr: ExprId) -> bool {
    match &body.exprs[expr] {
        Expr::Path(_) => true,
        Expr::MemberAccess { base, .. } | Expr::Index { base, .. } => is_place_expr(body, *base),
        _ => false,
    }
}
