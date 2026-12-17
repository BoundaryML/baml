//! One monomorphized MIR body to one BAML function (DESIGN.md section 6).
//!
//! The CFG becomes a dispatch loop: `__bb` names the current basic block and
//! every edge assigns it and continues. Cleanup blocks are dropped: a BAML
//! panic unwinds without running Rust drops.

use super::consts::int_literal;
use super::repr::{Pointer, panic, unreachable_stmt};
use super::{Ctx, Result};
use crate::baml_codegen::{Arm, Body, Expr as E, Function, Item, Pattern, Stmt as S, Ty as B};
use rustc_abi::{ExternAbi, FieldIdx};
use rustc_middle::mir::{
    self, AssertKind, ConstValue, BasicBlock, BinOp, BorrowKind, CastKind, Local, NonDivergingIntrinsic, Operand,
    Place, PlaceElem, ProjectionElem, RawPtrKind, Rvalue, StatementKind, TerminatorKind, UnOp,
};
use rustc_middle::mir::PlaceTy;
use rustc_middle::ty::adjustment::PointerCoercion;
use std::collections::{HashMap, HashSet};
use rustc_middle::ty::{self, EarlyBinder, Instance, InstanceKind, ShimKind, Ty, TypeFoldable};

pub fn lower<'tcx>(cx: &mut Ctx<'tcx>, instance: Instance<'tcx>, name: String) -> Result<Function> {
    let tcx = cx.tcx;
    let instance = match super::leaf::lower(cx, instance, &name) {
        super::leaf::Leaf::Function(function) => return function,
        super::leaf::Leaf::Body(body) => body,
    };
    match instance.def {
        InstanceKind::Item(id) if !tcx.is_mir_available(id) => {
            let reason = format!("no MIR for `{}` (std boundary)", tcx.def_path_str(id));
            return stub(cx, instance, name, reason);
        }
        InstanceKind::Intrinsic(_) | InstanceKind::LlvmIntrinsic(..) | InstanceKind::Virtual(..) => {
            return Err(format!("`{instance}` has no body"));
        }
        _ => {}
    }
    let body = instance_body(tcx, instance);
    let mut fx = Fx { cx, instance, body, temps: 0, declared: HashSet::new(), undeclared: HashMap::new() };
    fx.function(name)
}

/// The MIR of `instance`. An intrinsic with a Rust fallback runs that.
fn instance_body<'tcx>(tcx: ty::TyCtxt<'tcx>, instance: Instance<'tcx>) -> &'tcx mir::Body<'tcx> {
    match instance.def {
        InstanceKind::Item(id) if tcx.intrinsic(id).is_some() => tcx.optimized_mir(id),
        _ => tcx.instance_mir(instance.def),
    }
}

/// The parameter and result types of `instance`, rust-call arguments untupled.
pub fn signature<'tcx>(cx: &Ctx<'tcx>, instance: Instance<'tcx>) -> Result<(Vec<Ty<'tcx>>, Ty<'tcx>)> {
    let tcx = cx.tcx;
    let has_body = match instance.def {
        InstanceKind::Item(id) => tcx.is_mir_available(id),
        InstanceKind::Intrinsic(_) | InstanceKind::LlvmIntrinsic(..) | InstanceKind::Virtual(..) => false,
        _ => true,
    };
    if has_body {
        let body = instance_body(tcx, instance);
        let mono = |t: Ty<'tcx>| {
            cx.strip_patterns(instance.instantiate_mir_and_normalize_erasing_regions(
                tcx,
                cx.env,
                EarlyBinder::bind(tcx, t),
            ))
        };
        let mut inputs = Vec::new();
        for l in body.args_iter() {
            let t = mono(body.local_decls[l].ty);
            match t.kind() {
                ty::Tuple(items) if body.spread_arg == Some(l) => inputs.extend(items.iter()),
                _ => inputs.push(t),
            }
        }
        return Ok((inputs, mono(body.local_decls[mir::RETURN_PLACE].ty)));
    }
    let sig = instance.ty(tcx, cx.env).fn_sig(tcx);
    let sig = tcx.instantiate_bound_regions_with_erased(sig);
    let sig = cx.strip_patterns(tcx.normalize_erasing_regions(cx.env, ty::Unnormalized::new(sig)));
    let inputs: Vec<Ty<'tcx>> = if sig.abi() == ExternAbi::RustCall {
        let (last, rest) = sig.inputs().split_last().ok_or("rust-call without arguments")?;
        let ty::Tuple(items) = last.kind() else {
            return Err("rust-call arguments are not a tuple".into());
        };
        rest.iter().copied().chain(items.iter()).collect()
    } else {
        sig.inputs().to_vec()
    };
    Ok((inputs, sig.output()))
}

/// The BAML parameters for `inputs`: `a{i}` for each that is not zero-sized.
pub fn params<'tcx>(cx: &mut Ctx<'tcx>, inputs: &[Ty<'tcx>]) -> Result<Vec<(String, B)>> {
    let mut params = Vec::new();
    for (i, &input) in inputs.iter().enumerate() {
        if !cx.is_zst(input) {
            params.push((format!("a{i}"), cx.ty(input)?));
        }
    }
    Ok(params)
}

/// A function whose body cannot be lowered at all: its signature, and a
/// body that panics with the reason when called.
pub fn stub<'tcx>(cx: &mut Ctx<'tcx>, instance: Instance<'tcx>, name: String, reason: String) -> Result<Function> {
    let (inputs, output) = signature(cx, instance)?;
    let params = params(cx, &inputs)?;
    let result = cx.ty(output)?;
    let body = vec![cx.hole(reason)];
    Ok(Function { name, params, result, body: Body::Block(body) })
}

/// Where a MIR place lives in BAML.
enum Lv<'tcx> {
    /// A readable, assignable BAML expression.
    Path(E),
    /// A get/set pointer object.
    Cell(E),
    /// An unsized slice place: the view object itself.
    View(E),
    /// An object reached through a pointer to it: assigning to the place
    /// overwrites the object's contents, which every alias sees.
    Object(E, Ty<'tcx>),
}

struct Fx<'a, 'tcx> {
    cx: &'a mut Ctx<'tcx>,
    instance: Instance<'tcx>,
    body: &'tcx mir::Body<'tcx>,
    temps: usize,
    declared: HashSet<Local>,
    undeclared: HashMap<Local, String>,
}

fn local(l: Local) -> String {
    format!("l{}", l.as_usize())
}

fn jump(target: BasicBlock) -> Vec<S> {
    vec![
        S::Assign(E::var("__bb"), "=", E::Integer(target.as_usize() as u128)),
        S::Continue,
    ]
}

impl<'tcx> Fx<'_, 'tcx> {
    fn mono<T: TypeFoldable<ty::TyCtxt<'tcx>>>(&self, v: T) -> T {
        let v = self
            .instance
            .instantiate_mir_and_normalize_erasing_regions(self.cx.tcx, self.cx.env, EarlyBinder::bind(self.cx.tcx, v));
        self.cx.strip_patterns(v)
    }

    fn local_ty(&self, l: Local) -> Ty<'tcx> {
        self.mono(self.body.local_decls[l].ty)
    }

    fn temp(&mut self, pre: &mut Vec<S>, value: E) -> E {
        if matches!(value, E::Var(_) | E::Integer(_) | E::Bool(_) | E::Null) {
            return value;
        }
        self.temps += 1;
        let name = format!("t{}", self.temps);
        pre.push(S::Let(name.clone(), None, value));
        E::var(name)
    }

    fn hole(&mut self, reason: String) -> S {
        self.cx.hole(reason)
    }

    fn function(&mut self, name: String) -> Result<Function> {
        let body = self.body;
        let mut params = Vec::new();
        let mut prelude = Vec::new();
        for l in body.args_iter() {
            let t = self.local_ty(l);
            if self.cx.is_zst(t) {
                continue;
            }
            self.declared.insert(l);
            if body.spread_arg == Some(l) {
                let ty::Tuple(items) = t.kind() else {
                    return self.cx.error("spread argument is not a tuple");
                };
                let mut fields = Vec::new();
                for (i, item) in items.iter().enumerate() {
                    if self.cx.is_zst(item) {
                        continue;
                    }
                    let param = format!("{}_{i}", local(l));
                    params.push((param.clone(), self.cx.ty(item)?));
                    fields.push((format!("f{i}"), E::var(param)));
                }
                let class = self.cx.struct_class(t)?;
                prelude.push(S::Let(local(l), None, E::Construct(class, fields)));
            } else {
                params.push((local(l), self.cx.ty(t)?));
            }
        }
        let result = self.cx.ty(self.local_ty(mir::RETURN_PLACE))?;
        for (l, decl) in body.local_decls.iter_enumerated() {
            let t = self.local_ty(l);
            if l.as_usize() >= 1 && l.as_usize() <= body.arg_count || self.cx.is_zst(t) {
                continue;
            }
            let declared = self.cx.ty(t).and_then(|ty| Ok((ty, self.cx.placeholder(t, 0)?)));
            match declared {
                Ok((ty, value)) => {
                    self.declared.insert(l);
                    prelude.push(S::Let(local(l), Some(ty), value));
                }
                Err(e) => {
                    self.undeclared.insert(l, format!("local of type `{}`: {e}", decl.ty));
                }
            }
        }
        let mut arms = Vec::new();
        // Blocks behind a switch on a constant (`if cfg!(debug_assertions)`)
        // that this instance never takes are left out.
        let reachable = mir::traversal::mono_reachable_as_bitset(body, self.cx.tcx, self.instance);
        for (bb, data) in body.basic_blocks.iter_enumerated() {
            if data.is_cleanup || !reachable.contains(bb) {
                continue;
            }
            let mut out = Vec::new();
            let lowered = (|| {
                for statement in &data.statements {
                    self.statement(&statement.kind, &mut out)?;
                }
                self.terminator(&data.terminator().kind, &mut out)
            })();
            if let Err(reason) = lowered {
                out = vec![self.hole(reason)];
            }
            arms.push(Arm {
                pattern: Pattern::Literal(E::Integer(bb.as_usize() as u128)),
                guard: None,
                body: E::Block(out, None),
            });
        }
        arms.push(Arm {
            pattern: Pattern::Wildcard,
            guard: None,
            body: E::Block(vec![unreachable_stmt("no such basic block")], None),
        });
        let mut stmts = prelude;
        stmts.push(S::Let("__bb".into(), None, E::Integer(0)));
        stmts.push(S::While(
            E::Bool(true),
            vec![S::Eval(E::Match(Box::new(E::var("__bb")), arms))],
        ));
        Ok(Function { name, params, result, body: Body::Block(stmts) })
    }

    fn statement(&mut self, kind: &StatementKind<'tcx>, out: &mut Vec<S>) -> Result<()> {
        match kind {
            StatementKind::Assign(assign) => {
                let (place, rvalue) = &**assign;
                if self.cx.is_zst(self.place_ty(place).ty) {
                    return Ok(());
                }
                let value = self.rvalue(rvalue, out)?;
                self.write(place, value, out)
            }
            StatementKind::Intrinsic(intrinsic) => match &**intrinsic {
                NonDivergingIntrinsic::Assume(_) => Ok(()),
                NonDivergingIntrinsic::CopyNonOverlapping(_) => self.cx.error("copy_nonoverlapping"),
            },
            StatementKind::SetDiscriminant { .. } => self.cx.error("SetDiscriminant"),
            _ => Ok(()),
        }
    }

    // Places.

    fn place_ty(&self, place: &Place<'tcx>) -> PlaceTy<'tcx> {
        let pt = place.ty(&self.body.local_decls, self.cx.tcx);
        PlaceTy { ty: self.mono(pt.ty), variant_index: pt.variant_index }
    }

    fn prefix_ty(&self, place: &Place<'tcx>, len: usize) -> PlaceTy<'tcx> {
        let pt = Place::ty_from(place.local, &place.projection[..len], &self.body.local_decls, self.cx.tcx);
        PlaceTy { ty: self.mono(pt.ty), variant_index: pt.variant_index }
    }

    /// Lowers `place`. With `snapshot`, every index and pointer read on the
    /// way is bound to a temporary first, so a pointer made from the result
    /// keeps naming the same location after those locals change.
    fn place(&mut self, place: &Place<'tcx>, snapshot: bool, pre: &mut Vec<S>) -> Result<Lv<'tcx>> {
        let mut lv = if self.cx.is_zst(self.local_ty(place.local)) {
            Lv::Path(E::Null)
        } else if let Some(reason) = self.undeclared.get(&place.local) {
            return Err(reason.clone());
        } else {
            Lv::Path(E::var(local(place.local)))
        };
        for (i, elem) in place.projection.iter().enumerate() {
            let base = self.prefix_ty(place, i);
            let projected = self.prefix_ty(place, i + 1);
            if self.cx.is_zst(base.ty) || (self.cx.is_zst(projected.ty) && !matches!(elem, ProjectionElem::Downcast(..))) {
                lv = Lv::Path(E::Null);
                continue;
            }
            lv = match elem {
                PlaceElem::Deref => {
                    let Some((pointee, mutable)) = self.cx.pointee(base.ty) else {
                        return self.cx.error(format!("deref of `{}`", base.ty));
                    };
                    let value = self.read(lv);
                    let object = self.cx.is_aggregate(pointee);
                    match self.cx.pointer(pointee, mutable) {
                        Pointer::Direct if object => Lv::Object(self.temp(pre, value), pointee),
                        Pointer::Direct if snapshot => Lv::Path(self.temp(pre, value)),
                        Pointer::Direct => Lv::Path(value),
                        Pointer::View(_) => Lv::View(self.temp(pre, value)),
                        Pointer::Cell if snapshot => Lv::Cell(self.temp(pre, value)),
                        Pointer::Cell => Lv::Cell(value),
                    }
                }
                PlaceElem::Field(..) if self.cx.transparent(base.ty).is_some() => lv,
                // `Box<T>` is its pointer: its `Unique<T>` field is that
                // pointer, rewrapped; the allocator is zero-sized.
                PlaceElem::Field(_, field_ty) if base.ty.is_box() => {
                    let pointer = Ty::new_mut_ptr(self.cx.tcx, base.ty.expect_boxed_ty());
                    let value = self.read(lv);
                    Lv::Path(self.cx.rewrap(value, pointer, self.mono(field_ty))?)
                }
                PlaceElem::Field(..) if self.cx.mapped(base.ty).is_some() => {
                    return self.cx.error(format!("internals of `{}` in `{place:?}`, which only leaf functions see", base.ty));
                }
                PlaceElem::Field(field, _) => {
                    let Some(e) = self.object(lv, pre) else {
                        return self.cx.error("field of a non-object place");
                    };
                    Lv::Path(e.field(self.cx.field_name(base.ty, base.variant_index, field)))
                }
                PlaceElem::Downcast(_, variant) => {
                    let Some(e) = self.object(lv, pre) else {
                        return self.cx.error("downcast of a non-object place");
                    };
                    let helper = self.cx.narrow_helper(base.ty, variant)?;
                    let narrowed = E::var(helper).call(vec![e]);
                    self.temps += 1;
                    let name = format!("t{}", self.temps);
                    pre.push(S::Let(name.clone(), None, narrowed));
                    Lv::Path(E::var(name))
                }
                PlaceElem::Index(index) => {
                    let mut i = E::var(local(index));
                    if snapshot {
                        self.temps += 1;
                        let name = format!("t{}", self.temps);
                        pre.push(S::Let(name.clone(), None, i));
                        i = E::var(name);
                    }
                    self.index(lv, i)?
                }
                PlaceElem::ConstantIndex { offset, from_end, .. } => {
                    let offset = E::Integer(u128::from(offset));
                    let i = if from_end {
                        let len = match (&lv, base.ty.kind()) {
                            (Lv::View(v), _) => v.clone().field("len"),
                            (_, ty::Array(_, n)) => E::Integer(u128::from(
                                n.try_to_target_usize(self.cx.tcx).ok_or("array length")?,
                            )),
                            _ => return self.cx.error("constant index from end"),
                        };
                        len.binary("-", offset)
                    } else {
                        offset
                    };
                    self.index(lv, i)?
                }
                PlaceElem::Subslice { from, to, from_end: true } => {
                    let Lv::View(v) = lv else {
                        return self.cx.error("subslice of an array");
                    };
                    let ty::Slice(element) = base.ty.kind() else {
                        return self.cx.error("subslice of a non-slice");
                    };
                    let class = self.cx.view_class(*element)?;
                    let from = E::Integer(u128::from(from));
                    let view = E::Construct(
                        class,
                        vec![
                            ("base".into(), v.clone().field("base")),
                            ("start".into(), v.clone().field("start").binary("+", from.clone())),
                            (
                                "len".into(),
                                v.field("len").binary("-", from).binary("-", E::Integer(u128::from(to))),
                            ),
                        ],
                    );
                    Lv::View(self.temp(pre, view))
                }
                PlaceElem::OpaqueCast(_) | PlaceElem::UnwrapUnsafeBinder(_) => lv,
                _ => return self.cx.error(format!("projection `{elem:?}`")),
            };
        }
        Ok(lv)
    }

    fn index(&mut self, lv: Lv<'tcx>, i: E) -> Result<Lv<'tcx>> {
        Ok(match lv {
            Lv::Path(e) | Lv::Object(e, _) => Lv::Path(e.index(i)),
            Lv::View(v) => Lv::Path(v.clone().field("base").index(v.field("start").binary("+", i))),
            Lv::Cell(_) => return self.cx.error("index through a pointer object"),
        })
    }

    /// The object at `lv`, whose fields are places. A pointer object holds
    /// an enum value: its variant object is shared, so its fields are too.
    fn object(&mut self, lv: Lv<'tcx>, pre: &mut Vec<S>) -> Option<E> {
        match lv {
            Lv::Path(e) | Lv::Object(e, _) => Some(e),
            Lv::Cell(p) => Some(self.temp(pre, p.field("get").invoke(vec![]))),
            Lv::View(_) => None,
        }
    }

    fn read(&self, lv: Lv<'tcx>) -> E {
        match lv {
            Lv::Path(e) | Lv::View(e) | Lv::Object(e, _) => e,
            Lv::Cell(p) => p.field("get").invoke(vec![]),
        }
    }

    fn read_place(&mut self, place: &Place<'tcx>, pre: &mut Vec<S>) -> Result<E> {
        let lv = self.place(place, false, pre)?;
        Ok(self.read(lv))
    }

    fn write(&mut self, place: &Place<'tcx>, value: E, out: &mut Vec<S>) -> Result<()> {
        match self.place(place, false, out)? {
            Lv::Path(E::Null) => out.push(S::Eval(value)),
            Lv::Path(e) => out.push(S::Assign(e, "=", value)),
            Lv::Object(e, t) => {
                let helper = self.cx.assign_helper(t)?;
                out.push(S::Eval(E::var(helper).call(vec![e, value])));
            }
            Lv::Cell(p) => out.push(S::Eval(p.field("set").invoke(vec![value]))),
            Lv::View(_) => return self.cx.error("assignment to an unsized place"),
        }
        Ok(())
    }

    /// A reference of type `ref_ty` to `place`.
    fn borrow(&mut self, place: &Place<'tcx>, ref_ty: Ty<'tcx>, pre: &mut Vec<S>) -> Result<E> {
        let Some((pointee, mutable)) = self.cx.pointee(ref_ty) else {
            return self.cx.error(format!("borrow of type `{ref_ty}`"));
        };
        match self.cx.pointer(pointee, mutable) {
            Pointer::Direct | Pointer::View(_) => self.read_place(place, pre),
            Pointer::Cell => match self.place(place, true, pre)? {
                Lv::View(_) => self.cx.error("pointer object to an unsized place"),
                lv => self.pointer_to(lv, pointee, mutable, false),
            },
        }
    }

    // Values.

    fn operand(&mut self, operand: &Operand<'tcx>, pre: &mut Vec<S>) -> Result<E> {
        match operand {
            Operand::Copy(place) => {
                let t = self.place_ty(place).ty;
                let value = self.read_place(place, pre)?;
                self.cx.copy(value, t)
            }
            Operand::Move(place) => self.read_place(place, pre),
            Operand::Constant(c) => {
                let c = self.mono(**c);
                self.cx.constant(&c)
            }
            // UB checks guard against what BAML cannot express (misaligned or
            // null pointers), so only overflow checks keep their value.
            Operand::RuntimeChecks(check) => Ok(E::Bool(
                matches!(check, mir::RuntimeChecks::OverflowChecks) && check.value(self.cx.tcx.sess),
            )),
        }
    }

    fn operand_ty(&self, operand: &Operand<'tcx>) -> Ty<'tcx> {
        self.mono(operand.ty(&self.body.local_decls, self.cx.tcx))
    }

    fn rvalue(&mut self, rvalue: &Rvalue<'tcx>, pre: &mut Vec<S>) -> Result<E> {
        let t = self.mono(rvalue.ty(&self.body.local_decls, self.cx.tcx));
        match rvalue {
            Rvalue::Use(operand, ..) => self.operand(operand, pre),
            Rvalue::CopyForDeref(place) => self.read_place(place, pre),
            Rvalue::Ref(_, BorrowKind::Shared | BorrowKind::Fake(_) | BorrowKind::Mut { .. }, place)
            | Rvalue::RawPtr(RawPtrKind::Const | RawPtrKind::Mut | RawPtrKind::FakeForPtrMetadata, place) => {
                self.borrow(place, t, pre)
            }
            Rvalue::ThreadLocalRef(def) => {
                let (pointee, mutable) = self.cx.pointee(t).ok_or("thread-local reference type")?;
                self.cx.static_reference(*def, pointee, mutable)
            }
            Rvalue::Repeat(operand, count) => {
                let n = self.mono(*count).try_to_target_usize(self.cx.tcx).ok_or("repeat count")?;
                if n > 256 {
                    return self.cx.error(format!("array repeat of {n} elements"));
                }
                let element = self.operand_ty(operand);
                let value = self.operand(operand, pre)?;
                let value = self.temp(pre, value);
                let mut items = Vec::new();
                for _ in 0..n {
                    items.push(self.cx.copy(value.clone(), element)?);
                }
                Ok(E::Array(items))
            }
            Rvalue::Cast(kind, operand, target) => {
                let target = self.mono(*target);
                let source = self.operand_ty(operand);
                let value = self.operand(operand, pre)?;
                self.cast(kind, value, source, target, pre)
            }
            Rvalue::BinaryOp(op, operands) => {
                let (a, b) = &**operands;
                let operand_ty = self.operand_ty(a);
                let a = self.operand(a, pre)?;
                let b = self.operand(b, pre)?;
                self.binary(*op, a, b, operand_ty, t, pre)
            }
            Rvalue::UnaryOp(op, operand) => {
                let source = self.operand_ty(operand);
                let value = self.operand(operand, pre)?;
                match op {
                    UnOp::Not if source.is_bool() => Ok(E::Not(Box::new(value))),
                    UnOp::Not => Ok(self.wrap(value.binary("^", int_literal(-1)), source)?),
                    UnOp::Neg if source.is_floating_point() => Ok(E::Float(0.0).binary("-", value)),
                    UnOp::Neg => self.wrap(E::Integer(0).binary("-", value), source),
                    UnOp::PtrMetadata => {
                        let pointee = self.cx.pointee(source).map(|(p, _)| p);
                        match pointee.map(|p| self.cx.pointer(p, true)) {
                            Some(Pointer::View(_)) => Ok(value.field("len")),
                            _ => Ok(E::Null),
                        }
                    }
                }
            }
            Rvalue::Discriminant(place) => {
                let scrutinee_ty = self.place_ty(place).ty;
                if self.cx.is_zst(scrutinee_ty) {
                    return self.cx.zst_discriminant(scrutinee_ty);
                }
                let value = self.read_place(place, pre)?;
                let helper = self.cx.discriminant_helper(scrutinee_ty)?;
                Ok(E::var(helper).call(vec![value]))
            }
            Rvalue::Aggregate(kind, operands) => self.aggregate(kind, operands, t, pre),
            _ => self.cx.error(format!("rvalue `{rvalue:?}`")),
        }
    }

    fn aggregate(
        &mut self,
        kind: &mir::AggregateKind<'tcx>,
        operands: &rustc_index::IndexSlice<FieldIdx, Operand<'tcx>>,
        t: Ty<'tcx>,
        pre: &mut Vec<S>,
    ) -> Result<E> {
        let mut values = Vec::new();
        for operand in operands.iter() {
            let ty = self.operand_ty(operand);
            let value = self.operand(operand, pre)?;
            values.push((ty, value));
        }
        let variant = match kind {
            mir::AggregateKind::Array(_) => {
                return Ok(E::Array(values.into_iter().map(|(_, v)| v).collect()));
            }
            mir::AggregateKind::Adt(_, _, _, _, Some(active)) => {
                let Some((payload, payload_ty)) = self.cx.union_payload(t) else {
                    return self.cx.union_value(t, *active, values.into_iter().next().map(|(_, v)| v));
                };
                return match values.into_iter().next() {
                    Some((_, value)) if *active == payload => Ok(value),
                    _ => self.cx.placeholder(payload_ty, 0),
                };
            }
            mir::AggregateKind::Adt(..) if self.cx.transparent(t).is_some() => {
                return Ok(values.into_iter().next().map_or(E::Null, |(_, v)| v));
            }
            mir::AggregateKind::Adt(..) if t.is_box() => {
                let (unique_ty, unique) = values.into_iter().next().ok_or("box without a pointer")?;
                let pointer = Ty::new_mut_ptr(self.cx.tcx, t.expect_boxed_ty());
                return self.cx.rewrap(unique, unique_ty, pointer);
            }
            mir::AggregateKind::Adt(id, variant, ..) if self.cx.tcx.adt_def(*id).is_enum() => Some(*variant),
            mir::AggregateKind::Adt(..) | mir::AggregateKind::Tuple | mir::AggregateKind::Closure(..) => None,
            _ => return self.cx.error(format!("aggregate `{kind:?}`")),
        };
        let class = match variant {
            Some(v) => self.cx.variant_class(t, v)?,
            None => self.cx.struct_class(t)?,
        };
        let mut fields = Vec::new();
        for (i, (ty, value)) in values.into_iter().enumerate() {
            if self.cx.is_zst(ty) {
                continue;
            }
            fields.push((self.cx.field_name(t, variant, FieldIdx::from_usize(i)), value));
        }
        Ok(E::Construct(class, fields))
    }

    fn cast(&mut self, kind: &CastKind, value: E, source: Ty<'tcx>, target: Ty<'tcx>, pre: &mut Vec<S>) -> Result<E> {
        match kind {
            CastKind::IntToInt if source.is_bool() => Ok(value.select(E::Integer(1), E::Integer(0))),
            CastKind::IntToInt => self.wrap(value, target),
            CastKind::PointerCoercion(PointerCoercion::Unsize, _) => self.cx.unsize(value, source, target),
            CastKind::PtrToPtr | CastKind::PointerCoercion(PointerCoercion::MutToConstPointer, _)
                if self.same_repr(source, target) =>
            {
                Ok(value)
            }
            CastKind::Transmute => self.transmute(value, source, target, pre),
            CastKind::BoxDerefTransmute => self.cx.rewrap(value, source, target),
            CastKind::PtrToPtr | CastKind::PointerCoercion(PointerCoercion::MutToConstPointer, _) => {
                self.pointer_cast(value, source, target, pre)
            }
            CastKind::PointerCoercion(PointerCoercion::ReifyFnPointer(_), _) => {
                let &ty::FnDef(id, args) = source.kind() else {
                    return self.cx.error("reify of a non-fn-item");
                };
                let args = args.no_bound_vars().ok_or("late-bound fn item")?;
                let instance = Instance::expect_resolve(self.cx.tcx, self.cx.env, id, args, rustc_span::DUMMY_SP);
                self.cx.fn_value(instance, target)
            }
            CastKind::PointerCoercion(PointerCoercion::ClosureFnPointer(_), _) => {
                let &ty::Closure(id, args) = source.kind() else {
                    return self.cx.error("closure coercion of a non-closure");
                };
                // A coercible closure captures nothing: its body takes a
                // zero-sized environment and the untupled arguments.
                self.cx.fn_value(Instance::new_raw(id, args), target)
            }
            _ => self.cx.error(format!("cast {kind:?} `{source}` to `{target}`")),
        }
    }

    /// A transmute between layout-identical types: unwraps the source and
    /// rewraps the target through single-field wrappers until the two meet.
    fn transmute(&mut self, value: E, source: Ty<'tcx>, target: Ty<'tcx>, pre: &mut Vec<S>) -> Result<E> {
        if let Some(bytes) = self.int_bytes(value.clone(), source, target, pre)? {
            return Ok(bytes);
        }
        let mut targets = vec![target];
        while let Some((_, inner)) = self.cx.newtype_field(*targets.last().unwrap()) {
            targets.push(inner);
        }
        let mut current = (value, source);
        loop {
            let found = targets.iter().position(|&t| self.same_repr(current.1, t));
            let scalar = found.is_none().then(|| {
                targets.iter().enumerate().find_map(|(depth, &t)| {
                    let (from, to) = (current.1, t);
                    let value = current.0.clone();
                    if from.is_bool() && to.is_integral() {
                        Some((depth, value.select(E::Integer(1), E::Integer(0))))
                    } else if from.is_integral() && to.is_bool() {
                        Some((depth, value.binary("!=", E::Integer(0))))
                    } else {
                        None
                    }
                })
            });
            let niche = match (found, &scalar) {
                (None, Some(None)) | (None, None) => targets
                    .iter()
                    .position(|&t| self.niche_enum(t).is_some())
                    .map(|depth| (depth, targets[depth])),
                _ => None,
            };
            if let Some((depth, enum_ty)) = niche
                && current.1.is_integral()
            {
                let mut value = self.from_niche(current.0, current.1, enum_ty, pre)?;
                for &outer in targets[..depth].iter().rev() {
                    let (name, _) = self.cx.newtype_field(outer).ok_or("wrapper")?;
                    value = E::Construct(self.cx.struct_class(outer)?, vec![(name, value)]);
                }
                return Ok(value);
            }
            let found = match (found, scalar) {
                (Some(depth), _) => Some((depth, current.0.clone())),
                (None, Some(Some(hit))) => Some(hit),
                _ => None,
            };
            if let Some((depth, value)) = found {
                let mut value = value;
                for &outer in targets[..depth].iter().rev() {
                    let (name, _) = self.cx.newtype_field(outer).ok_or("wrapper")?;
                    value = E::Construct(self.cx.struct_class(outer)?, vec![(name, value)]);
                }
                return Ok(value);
            }
            let Some((name, inner)) = self.cx.newtype_field(current.1) else {
                return self.cx.error(format!("transmute `{source}` to `{target}`"));
            };
            current = (current.0.field(name), inner);
        }
    }

    /// An integer to or from its little-endian bytes (`to_ne_bytes`,
    /// `from_ne_bytes`), as a `[u8; N]` of the integer's size.
    fn int_bytes(&mut self, value: E, source: Ty<'tcx>, target: Ty<'tcx>, pre: &mut Vec<S>) -> Result<Option<E>> {
        let tcx = self.cx.tcx;
        let bytes = |t: Ty<'tcx>| match t.kind() {
            ty::Array(e, n) if *e == tcx.types.u8 => n.try_to_target_usize(tcx),
            _ => None,
        };
        let size = |t: Ty<'tcx>| t.primitive_size(tcx).bytes();
        if source.is_integral()
            && let Some(n) = bytes(target)
            && n == size(source)
        {
            let value = self.temp(pre, value);
            let items = (0..n)
                .map(|i| {
                    let shifted = if i == 0 { value.clone() } else { value.clone().binary(">>", E::Integer(8 * u128::from(i))) };
                    shifted.binary("&", E::Integer(255))
                })
                .collect();
            return Ok(Some(E::Array(items)));
        }
        if target.is_integral()
            && let Some(n) = bytes(source)
            && n == size(target)
        {
            let array = self.temp(pre, value);
            let mut sum = array.clone().index(E::Integer(0));
            for i in 1..n {
                sum = sum.binary("|", array.clone().index(E::Integer(u128::from(i))).binary("<<", E::Integer(8 * u128::from(i))));
            }
            if target.is_signed() && n < 8 {
                let spare = E::Integer(64 - 8 * u128::from(n));
                sum = sum.binary("<<", spare.clone()).binary(">>", spare);
            }
            return Ok(Some(sum));
        }
        Ok(None)
    }

    /// The niche encoding of enum `t`, if its tag lives in a field.
    fn niche_enum(&self, t: Ty<'tcx>) -> Option<rustc_abi::TagEncoding<rustc_abi::VariantIdx>> {
        if !matches!(t.kind(), ty::Adt(def, _) if def.is_enum()) {
            return None;
        }
        let layout = self.cx.tcx.layout_of(self.cx.env.as_query_input(t)).ok()?;
        match &layout.variants {
            rustc_abi::Variants::Multiple { tag_encoding: encoding @ rustc_abi::TagEncoding::Niche { .. }, .. } => {
                Some(encoding.clone())
            }
            _ => None,
        }
    }

    /// Decodes the integer `value` as niche-encoded enum `t`, following the
    /// rule in `rustc_abi::TagEncoding::Niche`.
    fn from_niche(&mut self, value: E, source: Ty<'tcx>, t: Ty<'tcx>, pre: &mut Vec<S>) -> Result<E> {
        let Some(rustc_abi::TagEncoding::Niche { untagged_variant, niche_variants, niche_start }) = self.niche_enum(t)
        else {
            return self.cx.error(format!("`{t}` is not niche-encoded"));
        };
        let value = self.temp(pre, value);
        let fields = self.cx.field_tys(t, Some(untagged_variant))?;
        let mut payload = None;
        for (i, field) in fields.into_iter().enumerate() {
            if self.cx.is_zst(field) {
                continue;
            }
            if payload.is_some() {
                return self.cx.error(format!("niche enum `{t}` with a multi-field payload"));
            }
            let name = self.cx.field_name(t, Some(untagged_variant), FieldIdx::from_usize(i));
            payload = Some((name, self.transmute(value.clone(), source, field, pre)?));
        }
        let mut result = E::Construct(self.cx.variant_class(t, untagged_variant)?, payload.into_iter().collect());
        for index in (niche_variants.start.as_u32()..=niche_variants.last.as_u32()).rev() {
            let variant = rustc_abi::VariantIdx::from_u32(index);
            if variant == untagged_variant {
                continue;
            }
            let tag = (u128::from(index - niche_variants.start.as_u32())).wrapping_add(niche_start);
            let tag = int_literal(self.cx.int_bits(source, tag));
            let class = self.cx.variant_class(t, variant)?;
            result = value.clone().binary("==", tag).select(E::Construct(class, vec![]), result);
        }
        Ok(result)
    }

    /// A pointer cast between pointees of one layout: from a wrapper object
    /// to the field it wraps (`UnsafeCell::get`), or from a frozen value to a
    /// raw pointer that is only read.
    fn pointer_cast(&mut self, value: E, source: Ty<'tcx>, target: Ty<'tcx>, pre: &mut Vec<S>) -> Result<E> {
        let (Some((from, from_mut)), Some((to, to_mut))) = (self.cx.pointee(source), self.cx.pointee(target)) else {
            return self.cx.error(format!("pointer cast `{source}` to `{target}`"));
        };
        let unsupported = || format!("pointer cast `{source}` to `{target}`");
        let (mut place, mut pointee) = match self.cx.pointer(from, from_mut) {
            Pointer::Direct if self.cx.is_aggregate(from) => (self.temp(pre, value), from),
            Pointer::Direct if self.same_repr(from, to) => {
                let value = self.temp(pre, value);
                return self.pointer_to(Lv::Path(value), to, to_mut, true);
            }
            Pointer::Cell if self.same_repr(from, to) => return Ok(value),
            _ => return Err(unsupported()),
        };
        loop {
            if self.same_repr(pointee, to) {
                return self.pointer_to(Lv::Path(place), to, to_mut, false);
            }
            let Some((name, inner)) = self.cx.newtype_field(pointee) else {
                return Err(unsupported());
            };
            place = place.field(name);
            pointee = inner;
        }
    }

    /// A pointer to the lowered place `lv`; `frozen` places reject writes.
    fn pointer_to(&mut self, lv: Lv<'tcx>, pointee: Ty<'tcx>, mutable: bool, frozen: bool) -> Result<E> {
        match (self.cx.pointer(pointee, mutable), lv) {
            (Pointer::Cell, Lv::Path(e) | Lv::Object(e, _)) => self.cx.reference(e, pointee, mutable, frozen),
            (Pointer::Cell, Lv::Cell(p)) => Ok(p),
            (_, lv) => Ok(self.read(lv)),
        }
    }

    fn same_repr(&mut self, a: Ty<'tcx>, b: Ty<'tcx>) -> bool {
        self.cx.same_repr(a, b)
    }

    // Integers. A BAML `int` holds every Rust integer up to 64 bits: signed
    // ones sign-extended, unsigned ones as the same bits.

    fn wrap(&self, value: E, t: Ty<'tcx>) -> Result<E> {
        let (width, signed) = self.cx.int_width(t);
        if width > 64 {
            return self.cx.error(format!("`{t}` is wider than 64 bits"));
        }
        if width == 64 {
            return Ok(value);
        }
        let mask = E::Integer((1u128 << width) - 1);
        if !signed {
            return Ok(value.binary("&", mask));
        }
        let sign = E::Integer(1u128 << (width - 1));
        Ok(value.binary("&", mask).binary("^", sign.clone()).binary("-", sign))
    }

    fn is_u64(&self, t: Ty<'tcx>) -> bool {
        matches!(self.cx.int_width(t), (64, false)) && t.is_integral()
    }

    fn binary(&mut self, op: BinOp, a: E, b: E, t: Ty<'tcx>, result: Ty<'tcx>, pre: &mut Vec<S>) -> Result<E> {
        if t.is_floating_point() {
            let symbol = match op {
                BinOp::Add => "+",
                BinOp::Sub => "-",
                BinOp::Mul => "*",
                BinOp::Div => "/",
                BinOp::Eq => "==",
                BinOp::Ne => "!=",
                BinOp::Lt => "<",
                BinOp::Le => "<=",
                BinOp::Gt => ">",
                BinOp::Ge => ">=",
                _ => return self.cx.error(format!("float {op:?}")),
            };
            return Ok(a.binary(symbol, b));
        }
        if self.cx.pointee(t).is_some() || t.is_fn_ptr() {
            return self.cx.error(format!("pointer {op:?} on `{t}`"));
        }
        if t.is_bool() {
            return Ok(match op {
                BinOp::BitAnd => a.binary("&&", b),
                BinOp::BitOr => a.binary("||", b),
                BinOp::BitXor | BinOp::Ne => a.binary("!=", b),
                BinOp::Eq => a.binary("==", b),
                _ => return self.cx.error(format!("bool {op:?}")),
            });
        }
        let unsigned64 = self.is_u64(t);
        Ok(match op {
            BinOp::Add | BinOp::AddUnchecked => self.wrap(a.binary("+", b), t)?,
            BinOp::Sub | BinOp::SubUnchecked => self.wrap(a.binary("-", b), t)?,
            BinOp::Mul | BinOp::MulUnchecked => self.wrap(a.binary("*", b), t)?,
            BinOp::Div if unsigned64 => E::var(self.cx.u64_helper("div")).call(vec![a, b]),
            BinOp::Rem if unsigned64 => E::var(self.cx.u64_helper("rem")).call(vec![a, b]),
            BinOp::Div => self.wrap(a.binary("/", b), t)?,
            BinOp::Rem => a.binary("%", b),
            BinOp::BitAnd => a.binary("&", b),
            BinOp::BitOr => a.binary("|", b),
            BinOp::BitXor => a.binary("^", b),
            BinOp::Shl | BinOp::ShlUnchecked => {
                let (width, _) = self.cx.int_width(t);
                let amount = b.binary("&", E::Integer(u128::from(width - 1)));
                self.wrap(a.binary("<<", amount), t)?
            }
            BinOp::Shr | BinOp::ShrUnchecked => {
                let (width, _) = self.cx.int_width(t);
                let amount = b.binary("&", E::Integer(u128::from(width - 1)));
                if unsigned64 {
                    E::var(self.cx.u64_helper("shr")).call(vec![a, amount])
                } else {
                    a.binary(">>", amount)
                }
            }
            BinOp::Eq => a.binary("==", b),
            BinOp::Ne => a.binary("!=", b),
            BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
                let symbol = match op {
                    BinOp::Lt => "<",
                    BinOp::Le => "<=",
                    BinOp::Gt => ">",
                    _ => ">=",
                };
                if unsigned64 {
                    let flip = int_literal(i64::MIN);
                    a.binary("^", flip.clone()).binary(symbol, b.binary("^", flip))
                } else {
                    a.binary(symbol, b)
                }
            }
            BinOp::Cmp => {
                // `Ordering`'s variants in declaration order: Less, Equal, Greater.
                let a = self.temp(pre, a);
                let b = self.temp(pre, b);
                let less = self.binary(BinOp::Lt, a.clone(), b.clone(), t, result, pre)?;
                let mut variants = Vec::new();
                for index in 0..3 {
                    let class = self.cx.variant_class(result, rustc_abi::VariantIdx::from_u32(index))?;
                    variants.push(E::Construct(class, vec![]));
                }
                let greater = variants.pop().unwrap();
                let equal = variants.pop().unwrap();
                let less_value = variants.pop().unwrap();
                less.select(less_value, a.binary("==", b).select(equal, greater))
            }
            BinOp::AddWithOverflow | BinOp::SubWithOverflow | BinOp::MulWithOverflow => {
                let a = self.temp(pre, a);
                let b = self.temp(pre, b);
                let symbol = match op {
                    BinOp::AddWithOverflow => "+",
                    BinOp::SubWithOverflow => "-",
                    _ => "*",
                };
                let raw = self.temp(pre, a.clone().binary(symbol, b.clone()));
                let wrapped = self.temp(pre, self.wrap(raw.clone(), t)?);
                let overflow = self.overflowed(op, &a, &b, &raw, &wrapped, t)?;
                let class = self.cx.struct_class(result)?;
                E::Construct(class, vec![("f0".into(), wrapped), ("f1".into(), overflow)])
            }
            _ => return self.cx.error(format!("integer {op:?}")),
        })
    }

    fn overflowed(&mut self, op: BinOp, a: &E, b: &E, raw: &E, wrapped: &E, t: Ty<'tcx>) -> Result<E> {
        let (width, signed) = self.cx.int_width(t);
        if width < 64 {
            return Ok(wrapped.clone().binary("!=", raw.clone()));
        }
        let div = self.cx.u64_helper("div");
        let zero = || E::Integer(0);
        let flip = int_literal(i64::MIN);
        let ult = |x: E, y: E| x.binary("^", flip.clone()).binary("<", y.binary("^", flip.clone()));
        Ok(match (op, signed) {
            (BinOp::AddWithOverflow, true) => a
                .clone()
                .binary("^", raw.clone())
                .binary("&", b.clone().binary("^", raw.clone()))
                .binary("<", zero()),
            (BinOp::SubWithOverflow, true) => a
                .clone()
                .binary("^", b.clone())
                .binary("&", a.clone().binary("^", raw.clone()))
                .binary("<", zero()),
            (BinOp::AddWithOverflow, false) => ult(raw.clone(), a.clone()),
            (BinOp::SubWithOverflow, false) => ult(a.clone(), b.clone()),
            (_, true) => a.clone().binary("!=", zero()).binary(
                "&&",
                raw.clone()
                    .binary("/", a.clone())
                    .binary("!=", b.clone())
                    .binary("||", a.clone().binary("==", int_literal(-1)).binary("&&", b.clone().binary("==", int_literal(i64::MIN)))),
            ),
            (_, false) => a.clone().binary("!=", zero()).binary(
                "&&",
                E::var(div).call(vec![raw.clone(), a.clone()]).binary("!=", b.clone()),
            ),
        })
    }

    // Terminators.

    fn terminator(&mut self, kind: &TerminatorKind<'tcx>, out: &mut Vec<S>) -> Result<()> {
        match kind {
            TerminatorKind::Goto { target }
            | TerminatorKind::FalseEdge { real_target: target, .. }
            | TerminatorKind::FalseUnwind { real_target: target, .. } => out.extend(jump(*target)),
            TerminatorKind::SwitchInt { discr, targets } => {
                let t = self.operand_ty(discr);
                let value = self.operand(discr, out)?;
                let value = self.temp(out, value);
                for (case, target) in targets.iter() {
                    let test = if t.is_bool() {
                        if case == 0 { E::Not(Box::new(value.clone())) } else { value.clone() }
                    } else {
                        value.clone().binary("==", int_literal(self.cx.int_bits(t, case)))
                    };
                    out.push(S::If(test, jump(target), None));
                }
                out.extend(jump(targets.otherwise()));
            }
            TerminatorKind::Return => {
                if self.cx.is_zst(self.local_ty(mir::RETURN_PLACE)) {
                    out.push(S::Return(E::Null));
                } else {
                    out.push(S::Return(E::var(local(mir::RETURN_PLACE))));
                }
            }
            TerminatorKind::Unreachable => out.push(unreachable_stmt("entered unreachable code")),
            TerminatorKind::UnwindResume | TerminatorKind::UnwindTerminate(_) => {
                out.push(unreachable_stmt("unwind"))
            }
            TerminatorKind::Assert { cond, expected, msg, target, .. } => {
                let cond = self.operand(cond, out)?;
                let failed = if *expected { E::Not(Box::new(cond)) } else { cond };
                out.push(S::If(failed, vec![unreachable_stmt(assert_message(msg))], None));
                out.extend(jump(*target));
            }
            TerminatorKind::Drop { place, target, .. } => {
                let t = self.place_ty(place).ty;
                let glue = Instance::resolve_drop_glue(self.cx.tcx, t);
                if !matches!(glue.def, InstanceKind::Shim(ShimKind::DropGlue(_, None))) {
                    let pointer = Ty::new_mut_ptr(self.cx.tcx, t);
                    let args = if self.cx.is_zst(pointer) { vec![] } else { vec![self.borrow(place, pointer, out)?] };
                    let name = self.cx.function(glue)?;
                    out.push(S::Eval(E::var(name).call(args)));
                }
                out.extend(jump(*target));
            }
            TerminatorKind::Call { func, args, destination, target, .. } => {
                let call = self.call(func, args, out)?;
                match call {
                    Some(call) if self.cx.is_zst(self.place_ty(destination).ty) => out.push(S::Eval(call)),
                    Some(call) => self.write(destination, call, out)?,
                    None => {}
                }
                match target {
                    Some(target) => out.extend(jump(*target)),
                    None => out.push(unreachable_stmt("returned from a diverging call")),
                }
            }
            _ => return self.cx.error(format!("terminator `{kind:?}`")),
        }
        Ok(())
    }

    /// The call expression, or `None` when the call lowers to nothing.
    fn call(
        &mut self,
        func: &Operand<'tcx>,
        args: &[rustc_span::Spanned<Operand<'tcx>>],
        out: &mut Vec<S>,
    ) -> Result<Option<E>> {
        let tcx = self.cx.tcx;
        let func_ty = self.operand_ty(func);
        if let ty::FnPtr(..) = func_ty.kind() {
            // A fn pointer is a BAML function value.
            let callee = self.operand(func, out)?;
            let callee = self.temp(out, callee);
            let mut values = Vec::new();
            for arg in args {
                let t = self.operand_ty(&arg.node);
                let value = self.operand(&arg.node, out)?;
                if !self.cx.is_zst(t) {
                    values.push(value);
                }
            }
            return Ok(Some(callee.invoke(values)));
        }
        let &ty::FnDef(id, generic_args) = func_ty.kind() else {
            return self.cx.error(format!("indirect call through `{func_ty}`"));
        };
        let generic_args = generic_args.no_bound_vars().ok_or("late-bound fn item")?;
        let path = tcx.def_path_str(id);
        // A panic with a constant message panics with it directly. Other
        // `core` panics are lowered from MIR down to the `panic_fmt` leaf,
        // which formats their message; `std`'s `begin_panic` boxes a payload
        // of any type, which has no message.
        let core_panic = path.starts_with("core::panicking::");
        if core_panic || path.starts_with("std::panicking::") || path.starts_with("std::rt::begin_panic") {
            let message = args
                .first()
                .and_then(|a| match &a.node {
                    Operand::Constant(c) => {
                        let c = self.mono(**c);
                        let value = c.const_.eval(tcx, self.cx.env, c.span).ok()?;
                        if !matches!(value, ConstValue::Slice { .. }) {
                            return None;
                        }
                        let bytes = value.try_get_slice_bytes_for_diagnostics(tcx)?;
                        String::from_utf8(bytes.to_vec()).ok()
                    }
                    _ => None,
                });
            match message {
                Some(message) => {
                    out.push(unreachable_stmt(&message));
                    return Ok(None);
                }
                None if !core_panic => {
                    out.push(unreachable_stmt("explicit panic"));
                    return Ok(None);
                }
                None => {}
            }
        }
        let instance = Instance::expect_resolve(tcx, self.cx.env, id, generic_args, rustc_span::DUMMY_SP);
        let mut values = Vec::new();
        let rust_call = func_ty.fn_sig(tcx).abi() == ExternAbi::RustCall;
        for (i, arg) in args.iter().enumerate() {
            let t = self.operand_ty(&arg.node);
            let value = self.operand(&arg.node, out)?;
            if rust_call && i + 1 == args.len() {
                let ty::Tuple(items) = t.kind() else {
                    return self.cx.error("rust-call arguments are not a tuple");
                };
                let tuple = self.temp(out, value);
                for (j, item) in items.iter().enumerate() {
                    if !self.cx.is_zst(item) {
                        values.push(tuple.clone().field(format!("f{j}")));
                    }
                }
            } else if !self.cx.is_zst(t) {
                values.push(value);
            }
        }
        let fallback = matches!(instance.def, InstanceKind::Item(id) if tcx.intrinsic(id).is_some());
        if fallback && let Ok(lowered) = self.intrinsic(instance.def_id(), instance, values.clone(), func_ty, out) {
            return Ok(lowered);
        }
        match instance.def {
            InstanceKind::Intrinsic(intrinsic) => self.intrinsic(intrinsic, instance, values, func_ty, out),
            InstanceKind::Shim(ShimKind::DropGlue(_, None)) => Ok(None),
            InstanceKind::Virtual(_, index) => {
                let mut values = values.into_iter();
                let object = values.next().ok_or("virtual call without a receiver")?;
                Ok(Some(object.field(format!("m{index}")).invoke(values.collect())))
            }
            _ => {
                let name = self.cx.function(instance)?;
                Ok(Some(E::var(name).call(values)))
            }
        }
    }

    fn intrinsic(
        &mut self,
        id: rustc_span::def_id::DefId,
        instance: Instance<'tcx>,
        args: Vec<E>,
        func_ty: Ty<'tcx>,
        out: &mut Vec<S>,
    ) -> Result<Option<E>> {
        let tcx = self.cx.tcx;
        let name = tcx.item_name(id);
        let sig = tcx.instantiate_bound_regions_with_erased(func_ty.fn_sig(tcx));
        let arg_ty = sig.inputs().first().copied();
        let mut args = args.into_iter();
        let mut next = || args.next().ok_or_else(|| format!("missing argument to `{name}`"));
        Ok(Some(match name.as_str() {
            "black_box" | "assert_inhabited" | "assert_zero_valid" | "assert_mem_uninitialized_valid" => {
                match next() {
                    Ok(v) => v,
                    Err(_) => return Ok(None),
                }
            }
            "assume" | "cold_path" => return Ok(None),
            "ub_checks" | "check_language_ub" | "overflow_checks" => E::Bool(false),
            "unreachable" | "abort" => {
                out.push(unreachable_stmt(&format!("intrinsic {name}")));
                return Ok(None);
            }
            "ptr_metadata" => {
                let value = next()?;
                let pointee = arg_ty.and_then(|t| self.cx.pointee(t)).map(|(p, _)| p);
                match pointee.map(|p| self.cx.pointer(p, true)) {
                    Some(Pointer::View(_)) => value.field("len"),
                    _ => E::Null,
                }
            }
            "wrapping_add" | "unchecked_add" => {
                let (a, b) = (next()?, next()?);
                self.wrap(a.binary("+", b), sig.output())?
            }
            "wrapping_sub" | "unchecked_sub" => {
                let (a, b) = (next()?, next()?);
                self.wrap(a.binary("-", b), sig.output())?
            }
            "saturating_add" | "saturating_sub" => {
                let t = arg_ty.ok_or("operand type")?;
                let (a, b) = (self.temp(out, next()?), self.temp(out, next()?));
                let add = name.as_str() == "saturating_add";
                let op = if add { "+" } else { "-" };
                let r = self.temp(out, a.clone().binary(op, b.clone()));
                let int = |v: i64| super::consts::int_literal(v);
                let nonneg = |e: E| e.binary(">=", E::Integer(0));
                match self.cx.int_width(t) {
                    (64, false) => {
                        let flip = || int(i64::MIN);
                        let below = |x: E, y: E| x.binary("^", flip()).binary("<", y.binary("^", flip()));
                        if add {
                            below(r.clone(), a).select(int(-1), r)
                        } else {
                            below(a, b).select(E::Integer(0), r)
                        }
                    }
                    (64, true) => {
                        let same_signs = nonneg(a.clone()).binary("==", nonneg(b));
                        let operands = if add { same_signs } else { E::Not(Box::new(same_signs)) };
                        let overflow = operands.binary("&&", nonneg(r.clone()).binary("!=", nonneg(a.clone())));
                        overflow.select(nonneg(a).select(int(i64::MAX), int(i64::MIN)), r)
                    }
                    (width, signed) => {
                        let (min, max) = if signed {
                            (-(1i64 << (width - 1)), (1i64 << (width - 1)) - 1)
                        } else {
                            (0, (1i64 << width) - 1)
                        };
                        r.clone().binary("<", int(min)).select(int(min), r.clone().binary(">", int(max)).select(int(max), r))
                    }
                }
            }
            "select_unpredictable" => {
                let (c, a, b) = (next()?, next()?, next()?);
                c.select(a, b)
            }
            "exact_div" => {
                let t = arg_ty.ok_or("operand type")?;
                let (a, b) = (next()?, next()?);
                if self.is_u64(t) {
                    E::var(self.cx.u64_helper("div")).call(vec![a, b])
                } else {
                    self.wrap(a.binary("/", b), t)?
                }
            }
            "integer_min" | "integer_max" => {
                let t = arg_ty.ok_or("operand type")?;
                let (a, b) = (self.temp(out, next()?), self.temp(out, next()?));
                let less = if self.is_u64(t) {
                    let flip = || int_literal(i64::MIN);
                    a.clone().binary("^", flip()).binary("<", b.clone().binary("^", flip()))
                } else {
                    a.clone().binary("<", b.clone())
                };
                if name.as_str() == "integer_min" { less.select(a, b) } else { less.select(b, a) }
            }
            "ctpop" | "cttz" | "cttz_nonzero" | "ctlz" | "ctlz_nonzero" => {
                let t = arg_ty.ok_or("operand type")?;
                let (width, _) = self.cx.int_width(t);
                let op = name.as_str().trim_end_matches("_nonzero");
                E::var(self.cx.bits_helper(op, width)).call(vec![next()?])
            }
            "wrapping_mul" | "unchecked_mul" => {
                let (a, b) = (next()?, next()?);
                self.wrap(a.binary("*", b), sig.output())?
            }
            "add_with_overflow" | "sub_with_overflow" | "mul_with_overflow" => {
                let op = match name.as_str() {
                    "add_with_overflow" => BinOp::AddWithOverflow,
                    "sub_with_overflow" => BinOp::SubWithOverflow,
                    _ => BinOp::MulWithOverflow,
                };
                let t = arg_ty.ok_or("operand type")?;
                let (a, b) = (next()?, next()?);
                self.binary(op, a, b, t, sig.output(), out)?
            }
            "atomic_fence" | "atomic_singlethreadfence" => return Ok(None),
            atomic if atomic.starts_with("atomic_") => {
                let op = atomic.trim_start_matches("atomic_");
                let pointer = self.temp(out, next()?);
                let old = pointer.clone().field("get").invoke(vec![]);
                let set = |v: E| S::Eval(pointer.clone().field("set").invoke(vec![v]));
                let value_ty = arg_ty.and_then(|t| self.cx.pointee(t)).map(|(p, _)| p).ok_or("atomic pointee")?;
                match op {
                    "load" => old,
                    "store" => {
                        out.push(set(next()?));
                        return Ok(None);
                    }
                    "cxchg" | "cxchgweak" => {
                        let (expected, new) = (next()?, next()?);
                        let old = self.temp(out, old);
                        let ok = self.temp(out, old.clone().binary("==", expected));
                        out.push(S::If(ok.clone(), vec![set(new)], None));
                        let class = self.cx.struct_class(sig.output())?;
                        E::Construct(class, vec![("f0".into(), old), ("f1".into(), ok)])
                    }
                    _ => {
                        let operand = next()?;
                        let old = self.temp(out, old);
                        let new = match op {
                            "xchg" => operand,
                            "xadd" => self.wrap(old.clone().binary("+", operand), value_ty)?,
                            "xsub" => self.wrap(old.clone().binary("-", operand), value_ty)?,
                            "and" => old.clone().binary("&", operand),
                            "or" => old.clone().binary("|", operand),
                            "xor" => old.clone().binary("^", operand),
                            _ => return self.cx.error(format!("intrinsic `{name}`")),
                        };
                        out.push(set(new));
                        old
                    }
                }
            }
            "write_box_via_move" => {
                let (boxed, value) = (self.temp(out, next()?), next()?);
                let pointee = arg_ty.and_then(|t| self.cx.pointee(t)).map(|(p, _)| p).ok_or("box pointee")?;
                let value = self.cx.rewrap(value, sig.inputs()[1], pointee)?;
                match self.cx.pointer(pointee, true) {
                    Pointer::Cell => {
                        out.push(S::Eval(boxed.clone().field("set").invoke(vec![value])));
                        boxed
                    }
                    _ => value,
                }
            }
            "slice_get_unchecked" => {
                let (view, i) = (self.temp(out, next()?), next()?);
                let element = view.clone().field("base").index(view.field("start").binary("+", i));
                let item_ptr = sig.output();
                let (pointee, mutable) = self.cx.pointee(item_ptr).ok_or("element pointer type")?;
                self.pointer_to(Lv::Path(element), pointee, mutable, false)?
            }
            "size_of" | "align_of" => {
                let t = instance.args.type_at(0);
                let layout = tcx
                    .layout_of(self.cx.env.as_query_input(t))
                    .map_err(|e| format!("layout of `{t}`: {e:?}"))?;
                let n = if name.as_str() == "size_of" { layout.size.bytes() } else { layout.align.abi.bytes() };
                E::Integer(u128::from(n))
            }
            _ => return self.cx.error(format!("intrinsic `{name}`")),
        }))
    }
}

/// The message core's panic for a failed MIR `Assert` prints.
fn assert_message<O>(kind: &AssertKind<O>) -> &'static str {
    use AssertKind::*;
    match kind {
        BoundsCheck { .. } => "index out of bounds",
        Overflow(BinOp::Add, ..) => "attempt to add with overflow",
        Overflow(BinOp::Sub, ..) => "attempt to subtract with overflow",
        Overflow(BinOp::Mul, ..) => "attempt to multiply with overflow",
        Overflow(BinOp::Div, ..) => "attempt to divide with overflow",
        Overflow(BinOp::Rem, ..) => "attempt to calculate the remainder with overflow",
        Overflow(BinOp::Shl, ..) => "attempt to shift left with overflow",
        Overflow(BinOp::Shr, ..) => "attempt to shift right with overflow",
        OverflowNeg(_) => "attempt to negate with overflow",
        DivisionByZero(_) => "attempt to divide by zero",
        RemainderByZero(_) => "attempt to calculate the remainder with a divisor of zero",
        _ => "assertion failed",
    }
}

impl<'tcx> Ctx<'tcx> {
    /// A pointer of type `*pointee` to the BAML place `e`. Only pointer
    /// objects need building: other representations are the value itself.
    /// A function value calling `instance`, typed as the fn pointer `target`.
    pub fn fn_value(&mut self, instance: Instance<'tcx>, target: Ty<'tcx>) -> Result<E> {
        let B::Function(params, result) = self.ty(target)? else {
            return self.error("fn pointer type");
        };
        let name = self.function(instance)?;
        let names: Vec<String> = (0..params.len()).map(|i| format!("a{i}")).collect();
        let call = E::var(name).call(names.iter().map(E::var).collect());
        let body = if matches!(*result, B::Void) {
            vec![S::Eval(call)]
        } else {
            vec![S::Return(call)]
        };
        Ok(E::Lambda(names.into_iter().zip(params).collect(), *result, body))
    }

    pub fn reference(&mut self, e: E, pointee: Ty<'tcx>, mutable: bool, frozen: bool) -> Result<E> {
        if !matches!(self.pointer(pointee, mutable), Pointer::Cell) {
            return Ok(e);
        }
        let class = self.cell_class(pointee)?;
        let value = self.ty(pointee)?;
        let set = if frozen {
            unreachable_stmt("write through a pointer to an immutable value")
        } else {
            S::Assign(e.clone(), "=", E::var("v"))
        };
        Ok(E::Construct(
            class,
            vec![
                ("get".into(), E::Lambda(vec![], value.clone(), vec![S::Return(e)])),
                ("set".into(), E::Lambda(vec![("v".into(), value)], B::Void, vec![set])),
            ],
        ))
    }

    /// A new object with the contents of object `e` of type `t`.
    pub fn duplicate(&mut self, e: E, t: Ty<'tcx>) -> Result<E> {
        let t = self.peel(t);
        Ok(match (t.kind(), self.mapped(t)) {
            (ty::Array(..), _) | (_, Some(super::repr::Mapped::Array(_))) => {
                let e = e.clone();
                e.clone().method("slice", vec![E::Integer(0), e.method("length", vec![])])
            }
            (_, Some(super::repr::Mapped::Cursor(element))) => {
                self.view(element, e.clone().field("base"), e.clone().field("start"), e.field("len"))?
            }
            (_, Some(super::repr::Mapped::Sorted(..))) => {
                let e = e.clone();
                e.clone().method("slice", vec![E::Integer(0), e.method("length", vec![])])
            }
            (_, Some(super::repr::Mapped::Entries(k, v))) => {
                self.entries_view(k, v, e.clone().field("base"), e.clone().field("start"), e.field("len"))?
            }
            (_, Some(super::repr::Mapped::Vacant(k, v))) => {
                self.vacant(k, v, e.clone().field("map"), e.clone().field("at"), e.field("key"))?
            }
            (_, Some(super::repr::Mapped::Occupied(k, v))) => self.occupied(k, v, e.clone().field("map"), e.field("at"))?,
            (_, Some(super::repr::Mapped::Table(t))) => self.table(t, e.clone().field("slots"), e.clone().field("index"), e.field("items"))?,
            (_, Some(super::repr::Mapped::Bucket(t))) => self.bucket(t, e.clone().field("table"), e.field("at"))?,
            (_, Some(super::repr::Mapped::RawIter(t))) => {
                self.raw_iter(t, e.clone().field("table"), e.clone().field("pos"), e.field("left"))?
            }
            (ty::Adt(def, _), _) if def.is_enum() => e,
            (_, Some(super::repr::Mapped::Arguments | super::repr::Mapped::Argument)) => e,
            (_, Some(super::repr::Mapped::Once)) => self.once(e.field("state")),
            _ => {
                let class = self.struct_class(t)?;
                let mut fields = Vec::new();
                for (i, field) in self.field_tys(t, None)?.into_iter().enumerate() {
                    if !self.is_zst(field) {
                        let f = self.field_name(t, None, FieldIdx::from_usize(i));
                        fields.push((f.clone(), e.clone().field(f)));
                    }
                }
                E::Construct(class, fields)
            }
        })
    }

    /// A function overwriting object `x` with the contents of `v`.
    pub fn assign_helper(&mut self, t: Ty<'tcx>) -> Result<String> {
        let t = self.peel(t);
        let name = self.helper_name("assign", t);
        if self.decls.contains_key(&name) {
            return Ok(name);
        }
        let value_ty = self.ty(t)?;
        let x = || E::var("x");
        let v = || E::var("v");
        let body = match (t.kind(), self.mapped(t)) {
            (ty::Array(..), _) | (_, Some(super::repr::Mapped::Array(_) | super::repr::Mapped::Sorted(..))) => {
                vec![
                    S::Let("c".into(), None, v().method("slice", vec![E::Integer(0), v().method("length", vec![])])),
                    S::Eval(x().method("clear", vec![])),
                    S::For("e".into(), E::var("c"), vec![S::Eval(x().method("push", vec![E::var("e")]))]),
                ]
            }
            (_, Some(super::repr::Mapped::Cursor(_) | super::repr::Mapped::Entries(..))) => ["base", "start", "len"]
                .into_iter()
                .map(|f| S::Assign(x().field(f), "=", v().field(f)))
                .collect(),
            (_, Some(super::repr::Mapped::Arguments)) => super::fmt::ARGUMENTS_FIELDS
                .into_iter()
                .map(|f| S::Assign(x().field(f), "=", v().field(f)))
                .collect(),
            (_, Some(super::repr::Mapped::Once)) => vec![S::Assign(x().field("state"), "=", v().field("state"))],
            (_, Some(super::repr::Mapped::Vacant(k, _))) => self
                .vacant_fields(k)
                .into_iter()
                .map(|f| S::Assign(x().field(f), "=", v().field(f)))
                .collect(),
            (_, Some(super::repr::Mapped::Table(_))) => ["slots", "index", "items"]
                .into_iter()
                .map(|f| S::Assign(x().field(f), "=", v().field(f)))
                .collect(),
            (_, Some(super::repr::Mapped::Bucket(_))) => ["table", "at"]
                .into_iter()
                .map(|f| S::Assign(x().field(f), "=", v().field(f)))
                .collect(),
            (_, Some(super::repr::Mapped::RawIter(_))) => ["table", "pos", "left"]
                .into_iter()
                .map(|f| S::Assign(x().field(f), "=", v().field(f)))
                .collect(),
            (_, Some(super::repr::Mapped::Occupied(..))) => ["map", "at"]
                .into_iter()
                .map(|f| S::Assign(x().field(f), "=", v().field(f)))
                .collect(),
            (_, Some(super::repr::Mapped::Argument)) => super::fmt::ARGUMENT_FIELDS
                .into_iter()
                .map(|f| S::Assign(x().field(f), "=", v().field(f)))
                .collect(),
            (ty::Adt(def, _), _) if def.is_enum() => return self.error(format!("overwrite of enum `{t}` in place")),
            _ => {
                let mut body = Vec::new();
                for (i, field) in self.field_tys(t, None)?.into_iter().enumerate() {
                    if !self.is_zst(field) {
                        let f = self.field_name(t, None, FieldIdx::from_usize(i));
                        body.push(S::Assign(x().field(f.clone()), "=", v().field(f)));
                    }
                }
                body
            }
        };
        self.decls.insert(
            name.clone(),
            Item::Function(Function {
                name: name.clone(),
                params: vec![("x".into(), value_ty.clone()), ("v".into(), value_ty)],
                result: B::Void,
                body: Body::Block(body),
            }),
        );
        Ok(name)
    }

    /// `value`, copied if `t` is a `Copy` aggregate so the two places do not
    /// share one BAML object.
    pub fn copy(&mut self, value: E, t: Ty<'tcx>) -> Result<E> {
        let t = self.peel(t);
        // Formatting values are never changed after they are built.
        let immutable = matches!(self.mapped(t), Some(super::repr::Mapped::Arguments | super::repr::Mapped::Argument));
        if self.is_zst(t) || !self.is_aggregate(t) || immutable {
            return Ok(value);
        }
        let helper = self.copy_helper(t)?;
        Ok(E::var(helper).call(vec![value]))
    }

    fn copy_helper(&mut self, t: Ty<'tcx>) -> Result<String> {
        let name = self.helper_name("copy", t);
        if self.decls.contains_key(&name) {
            return Ok(name);
        }
        self.decls.insert(name.clone(), Item::Comment(String::new()));
        let body = self.copy_body(t).inspect_err(|_| {
            self.decls.remove(&name);
        })?;
        let value_ty = self.ty(t)?;
        self.decls.insert(
            name.clone(),
            Item::Function(Function {
                name: name.clone(),
                params: vec![("x".into(), value_ty.clone())],
                result: value_ty,
                body: Body::Block(body),
            }),
        );
        Ok(name)
    }

    fn copy_body(&mut self, t: Ty<'tcx>) -> Result<Vec<S>> {
        let value_ty = self.ty(t)?;
        Ok(match t.kind() {
            ty::Array(element, _) => {
                let element = *element;
                let item = self.copy(E::var("e"), element)?;
                vec![
                    S::Let("r".into(), Some(value_ty.clone()), E::Array(vec![])),
                    S::For("e".into(), E::var("x"), vec![S::Eval(E::var("r").method("push", vec![item]))]),
                    S::Return(E::var("r")),
                ]
            }
            ty::Adt(def, _) if def.is_enum() => {
                let mut arms = Vec::new();
                for (index, _) in def.variants().iter_enumerated() {
                    let class = self.variant_class(t, index)?;
                    let value = self.copy_fields(t, Some(index), E::var("v"), class.clone())?;
                    arms.push(Arm {
                        pattern: Pattern::Binding("v".into(), Some(Box::new(Pattern::Type(B::Named(class))))),
                        guard: None,
                        body: value,
                    });
                }
                vec![S::Return(E::Match(Box::new(E::var("x")), arms))]
            }
            _ => {
                let class = self.struct_class(t)?;
                vec![S::Return(self.copy_fields(t, None, E::var("x"), class)?)]
            }
        })
    }

    fn copy_fields(&mut self, t: Ty<'tcx>, variant: Option<rustc_abi::VariantIdx>, from: E, class: String) -> Result<E> {
        let mut fields = Vec::new();
        for (i, field) in self.field_tys(t, variant)?.into_iter().enumerate() {
            if self.is_zst(field) {
                continue;
            }
            let name = self.field_name(t, variant, FieldIdx::from_usize(i));
            let value = self.copy(from.clone().field(name.clone()), field)?;
            fields.push((name, value));
        }
        Ok(E::Construct(class, fields))
    }

    /// The discriminant of a value of a zero-sized enum: its one inhabited
    /// variant's.
    pub fn zst_discriminant(&mut self, t: Ty<'tcx>) -> Result<E> {
        let ty::Adt(def, _) = t.kind() else {
            return Ok(E::Integer(0));
        };
        let layout = self
            .tcx
            .layout_of(self.env.as_query_input(t))
            .map_err(|e| format!("layout of `{t}`: {e:?}"))?;
        let rustc_abi::Variants::Single { index } = layout.variants else {
            return self.error(format!("zero-sized enum `{t}` with several variants"));
        };
        let value = def.discriminant_for_variant(self.tcx, index).val;
        Ok(int_literal(self.int_bits(t.discriminant_ty(self.tcx), value)))
    }

    /// A function narrowing an enum value to one variant's class. A call, not
    /// an inline `match`, so BAML's flow typing cannot see the argument's
    /// narrowed type and reject the fallback arm as unreachable.
    pub fn narrow_helper(&mut self, t: Ty<'tcx>, variant: rustc_abi::VariantIdx) -> Result<String> {
        let ty::Adt(def, _) = t.kind() else {
            return self.error(format!("downcast of `{t}`"));
        };
        let name = format!("{}__{}", self.helper_name("as", t), variant.as_u32());
        if self.decls.contains_key(&name) {
            return Ok(name);
        }
        let class = self.variant_class(t, variant)?;
        let mut arms = vec![Arm {
            pattern: Pattern::Binding("v".into(), Some(Box::new(Pattern::Type(B::Named(class.clone()))))),
            guard: None,
            body: E::var("v"),
        }];
        if def.variants().len() > 1 {
            arms.push(Arm { pattern: Pattern::Wildcard, guard: None, body: panic("wrong variant") });
        }
        let value_ty = self.ty(t)?;
        self.decls.insert(
            name.clone(),
            Item::Function(Function {
                name: name.clone(),
                params: vec![("x".into(), value_ty)],
                result: B::Named(class),
                body: Body::Block(vec![S::Return(E::Match(Box::new(E::var("x")), arms))]),
            }),
        );
        Ok(name)
    }

    /// A function from an enum value to its discriminant.
    /// The discriminant of variant `variant` of enum `t`, as the helper of
    /// `discriminant_helper` returns it. It is not the variant's index when
    /// the enum sets its discriminants (`Ordering::Less` is -1).
    pub fn discriminant_value(&self, t: Ty<'tcx>, variant: rustc_abi::VariantIdx) -> E {
        let ty::Adt(def, _) = t.kind() else { unreachable!("discriminant of a non-enum") };
        let value = def.discriminant_for_variant(self.tcx, variant).val;
        int_literal(self.int_bits(t.discriminant_ty(self.tcx), value))
    }

    pub fn discriminant_helper(&mut self, t: Ty<'tcx>) -> Result<String> {
        let ty::Adt(def, _) = t.kind() else {
            return self.error(format!("discriminant of `{t}`"));
        };
        let name = self.helper_name("discriminant", t);
        if self.decls.contains_key(&name) {
            return Ok(name);
        }
        let discr_ty = t.discriminant_ty(self.tcx);
        let mut arms = Vec::new();
        for (index, _) in def.variants().iter_enumerated() {
            let class = self.variant_class(t, index)?;
            let value = def.discriminant_for_variant(self.tcx, index).val;
            arms.push(Arm {
                pattern: Pattern::Type(B::Named(class)),
                guard: None,
                body: int_literal(self.int_bits(discr_ty, value)),
            });
        }
        let value_ty = self.ty(t)?;
        self.decls.insert(
            name.clone(),
            Item::Function(Function {
                name: name.clone(),
                params: vec![("x".into(), value_ty)],
                result: B::Int,
                body: Body::Block(vec![S::Return(E::Match(Box::new(E::var("x")), arms))]),
            }),
        );
        Ok(name)
    }

    /// `ctpop`, `cttz` or `ctlz` of a `width`-bit integer, bit by bit.
    pub fn bits_helper(&mut self, op: &str, width: u32) -> String {
        let name = format!("__{op}{width}");
        if self.decls.contains_key(&name) {
            return name;
        }
        let w = E::Integer(u128::from(width));
        let bit = || E::var("x").binary(">>", E::var("i")).binary("&", E::Integer(1)).binary("==", E::Integer(1));
        let step = |delta: &'static str| S::Assign(E::var("i"), delta, E::Integer(1));
        let body = match op {
            "ctpop" => vec![
                S::Let("c".into(), Some(B::Int), E::Integer(0)),
                S::Let("i".into(), Some(B::Int), E::Integer(0)),
                S::While(
                    E::var("i").binary("<", w.clone()),
                    vec![S::If(bit(), vec![S::Assign(E::var("c"), "+=", E::Integer(1))], None), step("+=")],
                ),
                S::Return(E::var("c")),
            ],
            "cttz" => vec![
                S::Let("i".into(), Some(B::Int), E::Integer(0)),
                S::While(
                    E::var("i").binary("<", w.clone()),
                    vec![S::If(bit(), vec![S::Return(E::var("i"))], None), step("+=")],
                ),
                S::Return(w),
            ],
            _ => vec![
                S::Let("i".into(), Some(B::Int), w.clone().binary("-", E::Integer(1))),
                S::While(
                    E::var("i").binary(">=", E::Integer(0)),
                    vec![
                        S::If(bit(), vec![S::Return(w.clone().binary("-", E::Integer(1)).binary("-", E::var("i")))], None),
                        step("-="),
                    ],
                ),
                S::Return(w),
            ],
        };
        self.decls.insert(
            name.clone(),
            Item::Function(Function {
                name: name.clone(),
                params: vec![("x".into(), B::Int)],
                result: B::Int,
                body: Body::Block(body),
            }),
        );
        name
    }

    pub fn u64_helper_name(&self, op: &str) -> String {
        format!("__u64_{op}")
    }

    /// Unsigned 64-bit division, remainder and logical shift over BAML's
    /// signed `int`.
    pub fn u64_helper(&mut self, op: &str) -> String {
        let name = self.u64_helper_name(op);
        if self.decls.contains_key(&name) {
            return name;
        }
        let a = || E::var("a");
        let b = || E::var("b");
        let flip = || int_literal(i64::MIN);
        let ult = |x: E, y: E| x.binary("^", flip()).binary("<", y.binary("^", flip()));
        let body = match op {
            "div" => vec![
                S::If(b().binary("<", E::Integer(0)), vec![S::Return(ult(a(), b()).select(E::Integer(0), E::Integer(1)))], None),
                S::If(a().binary(">=", E::Integer(0)), vec![S::Return(a().binary("/", b()))], None),
                S::Let(
                    "q".into(),
                    None,
                    a().binary(">>", E::Integer(1))
                        .binary("&", E::Integer(i64::MAX as u128))
                        .binary("/", b())
                        .binary("<<", E::Integer(1)),
                ),
                S::Let("r".into(), None, a().binary("-", E::var("q").binary("*", b()))),
                S::If(E::Not(Box::new(ult(E::var("r"), b()))), vec![S::Return(E::var("q").binary("+", E::Integer(1)))], None),
                S::Return(E::var("q")),
            ],
            "rem" => {
                let div = self.u64_helper("div");
                vec![S::Return(a().binary("-", E::var(div).call(vec![a(), b()]).binary("*", b())))]
            }
            _ => vec![
                S::If(b().binary("==", E::Integer(0)), vec![S::Return(a())], None),
                S::Return(
                    a().binary(">>", b()).binary(
                        "&",
                        E::Integer(1).binary("<<", E::Integer(64).binary("-", b())).binary("-", E::Integer(1)),
                    ),
                ),
            ],
        };
        self.decls.insert(
            name.clone(),
            Item::Function(Function {
                name: name.clone(),
                params: vec![("a".into(), B::Int), ("b".into(), B::Int)],
                result: B::Int,
                body: Body::Block(body),
            }),
        );
        name
    }
}
