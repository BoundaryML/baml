//! What the ownership check decides about a body, as code.

use baml_base::{Hold, LangPackage};
use baml_compiler2_hir_ty::{
    callable::{callable_signature, takes_a_place},
    infer::{MemberResolution, Receiver},
};
use baml_compiler2_ownership::{BindingLevel, Declared};
use baml_type::Ty;
use baml_words::BINDING_LIFETIME_CLASS;

use super::{
    AstExpr, AstExprId, BindingId, BlockId, CellId, Constant, Local, Lowered, LoweringContext,
    MethodCallee, MirBuilder, Name, Operand, Place, RuntimeTy, Rvalue, layout, lent::Origin,
};

impl<'db> LoweringContext<'_, 'db> {
    /// How a parameter is held at run time: a `mut` one is a `baml.sys._Place`.
    pub(super) fn parameter_type(&self, name: Option<&Name>, hold: Hold, ty: &Ty) -> RuntimeTy {
        if takes_a_place(hold, name) {
            self.place_type(ty)
        } else {
            self.convert_tir_ty_for_runtime(ty)
        }
    }

    /// Gives the value of a `mut` parameter, which came in a `baml.sys._Place`,
    /// a local of its own. It goes back when the function ends, if the parameter
    /// may get another one.
    pub(super) fn take_from_place(&mut self, index: usize, name: &Name, hold: Hold, ty: &Ty) {
        if !takes_a_place(hold, Some(name)) {
            return;
        }
        let binding = BindingId::parameter(self.state.current_scope, index);
        let place = Self::value_in_place(Place::local(self.state.binding_locals[&binding]));
        let ty = self.convert_tir_ty_for_runtime(ty);
        let value = self.declare_value(binding, name, ty);
        let value = self.value_place(value);
        self.assign_operand(value.clone(), Operand::Copy(place.clone()));
        let declared = Declared::Parameter(binding.scope, index);
        if self.ownership.replaced.contains(&declared) {
            let is_dropped = self.ownership.dropped.contains(&declared);
            self.put_back_at_end(&value, Origin::Place(place), is_dropped);
        }
    }

    /// Whether `expr` is a method that takes `mut self`, as a value.
    pub(super) fn names_changing_method(&self, expr: AstExprId) -> bool {
        let named = match self.body.exprs[expr] {
            AstExpr::GenericApply { base, .. } => base,
            _ => expr,
        };
        let Some(resolution @ MemberResolution::Method { receiver, .. }) =
            self.inference.callee_resolution(named)
        else {
            return false;
        };
        *receiver == Receiver::Unbound
            && resolution.callable(self.db).is_some_and(|method| {
                let first = callable_signature(self.db, method).params.first();
                first.is_some_and(|param| {
                    param.hold == Hold::Mut && !takes_a_place(param.hold, param.name.as_ref())
                })
            })
    }

    /// `Counter.add` as a value. Whoever calls a value hands it a place for
    /// each `mut` parameter, and a method gets its `mut self` as it is.
    pub(super) fn lower_changing_method(&mut self, expr: AstExprId, dest: Place) -> Lowered<()> {
        let ty = self.expr_ty(expr)?;
        let method = self.declare_captured_local(None, ty.clone());
        self.lower_expr_unnoted(expr, self.value_place(method))?;
        let closure =
            self.forwarding_closure(expr, &[method], |this, builder, params, result| {
                let callee = builder.declare_local(None, this.interner.intern_runtime_ty(&ty));
                let captured = Operand::Copy(Place::Deref(CellId::Capture(0)));
                builder.assign(Place::local(callee), Rvalue::Use(captured));
                let object = Self::value_in_place(Place::local(params[0].1));
                let mut call = Forwarded {
                    callee,
                    args: vec![Operand::Copy(object)],
                    layout: vec![None],
                    result,
                    done: builder.create_block(),
                };
                call.emit(builder, &params[1..]);
                builder.set_current_block(call.done);
            })?;
        self.builder.assign(dest, closure);
        Ok(())
    }

    /// `cart.finish` as a value, where `finish` takes `own self`: a closure that
    /// owns the cart until it is called.
    pub(super) fn lower_method_that_owns(
        &mut self,
        expr: AstExprId,
        dest: Place,
        callee: &MethodCallee<'db>,
        object: Operand,
    ) -> Lowered<()> {
        let ty = self.expr_ty(expr)?;
        let method = self.declare_captured_local(None, ty.clone());
        self.assign_bound_method(expr, self.value_place(method), callee, object.clone())?;
        let object_ty = match &object {
            Operand::Copy(Place::Local(local)) => self.local_decl_ty(*local),
            _ => RuntimeTy::Unknown,
        };
        let owned = self.make_owned(object, object_ty);
        let closure =
            self.forwarding_closure(expr, &[method, owned], |this, builder, params, result| {
                let callee = builder.declare_local(None, this.interner.intern_runtime_ty(&ty));
                let captured = Operand::Copy(Place::Deref(CellId::Capture(0)));
                builder.assign(Place::local(callee), Rvalue::Use(captured));
                let is_taken = Operand::Constant(Constant::Bool(true));
                builder.assign(Self::taken_from(1), Rvalue::Use(is_taken));
                let mut call = Forwarded {
                    callee,
                    args: Vec::new(),
                    layout: Vec::new(),
                    result,
                    done: builder.create_block(),
                };
                call.emit(builder, params);
                builder.set_current_block(call.done);
            })?;
        self.builder.assign(dest, closure);
        Ok(())
    }

    /// The value in the `baml.sys._Place` that `place` holds.
    pub(super) fn value_in_place(place: Place) -> Place {
        Place::Field {
            base: Box::new(place),
            field: 0,
        }
    }

    /// A new `baml.sys._Place` in `dest`, holding `value`.
    pub(super) fn make_place(&mut self, dest: Place, value: Operand, ty: &Ty) {
        let class = self.lang_class(LangPackage::Baml, &["sys"], "_Place");
        let element = self.ty_to_template(ty, &self.enclosing_generic_params());
        let kind = self.class_aggregate(class, vec![element]);
        let fields = vec![value];
        self.builder
            .assign(dest, Rvalue::Aggregate { kind, fields });
    }

    /// `binding_lifetime x`: the answer is known, so it is a constant object.
    pub(super) fn lower_binding_lifetime(&mut self, expr: AstExprId, dest: Place) -> Lowered<()> {
        let Some(answer) = self.ownership.lifetimes.get(&expr) else {
            return Err(self.internal_error("a binding's lifetime has no answer", expr));
        };
        let level = match answer.level {
            BindingLevel::Owns => "Owns",
            BindingLevel::BorrowMut => "BorrowMut",
            BindingLevel::Borrows => "Borrows",
            BindingLevel::Blocked => "Blocked",
            BindingLevel::DoesNotExist => "DoesNotExist",
        };
        let class = self.lang_class(LangPackage::Reflect, &[], BINDING_LIFETIME_CLASS);
        let Some(Ty::Enum(levels)) = layout::class_field_ty(self.db, class, &Name::new("level"))
        else {
            return Err(self.internal_error("a binding's lifetime has no level", expr));
        };
        let levels = self.enum_ref_of(&levels)?;
        let level = self.variant_constant(levels, &Name::new(level))?;
        let depends_on = self.temp(RuntimeTy::List(Box::new(RuntimeTy::String)));
        self.builder.assign(
            Place::local(depends_on),
            Rvalue::Array(
                crate::TyTemplate::from(crate::RealizedTy::string()),
                answer
                    .depends_on
                    .iter()
                    .map(|place| string(place))
                    .collect(),
            ),
        );
        let kind = self.class_aggregate(class, Vec::new());
        self.builder.assign(
            dest,
            Rvalue::Aggregate {
                kind,
                fields: vec![
                    Operand::Constant(level),
                    Operand::Copy(Place::local(depends_on)),
                    answer
                        .reason
                        .as_ref()
                        .map_or(Operand::Constant(Constant::Null), |reason| string(reason)),
                ],
            },
        );
        Ok(())
    }
}

/// A call of `callee` with the parameters of the closure it is in.
struct Forwarded {
    callee: Local,
    args: Vec<Operand>,
    /// The name of each argument that is optional.
    layout: Vec<Option<Name>>,
    result: Local,
    done: BlockId,
}

impl Forwarded {
    /// Passes on `params`, each with its name when it is optional. One that got
    /// no value is left out of the call.
    fn emit(&mut self, builder: &mut MirBuilder, params: &[(Option<Name>, Local)]) {
        let Some(((name, param), rest)) = params.split_first() else {
            builder.call_value(
                Operand::copy_local(self.callee),
                self.args.clone(),
                baml_type::CallLayout(self.layout.clone()),
                false,
                Place::local(self.result),
                self.done,
            );
            return;
        };
        let mut value = *param;
        if name.is_some() {
            let is_omitted = builder.declare_local(None, baml_type::RuntimeTyIn::Bool);
            builder.assign(
                Place::local(is_omitted),
                Rvalue::IsOmitted(Place::local(*param)),
            );
            let omitted = builder.create_block();
            let passed = builder.create_block();
            builder.branch(Operand::copy_local(is_omitted), omitted, passed);
            builder.set_current_block(omitted);
            self.emit(builder, rest);
            builder.set_current_block(passed);
            let ty = builder.local_decl(*param).ty.clone();
            value = builder.declare_local(None, ty);
            builder.assign(Place::local(value), Rvalue::Take(Place::local(*param)));
        }
        self.args.push(Operand::copy_local(value));
        self.layout.push(name.clone());
        self.emit(builder, rest);
        self.args.pop();
        self.layout.pop();
    }
}

fn string(text: &str) -> Operand {
    Operand::Constant(Constant::String(text.to_string()))
}
