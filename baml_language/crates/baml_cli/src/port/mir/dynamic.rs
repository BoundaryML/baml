//! Trait objects. A pointer to `dyn Trait` is an object with one function
//! field `m{i}` per method entry `i` of the trait's vtable, each bound to
//! the concrete value, and a `drop` field running its drop glue. Every
//! concrete type has the same vtable layout (rustc's `vtable_entries`), so
//! one class serves them all and a virtual call reads field `m{index}`.

use super::body::signature;
use super::repr::{Pointer, unreachable_stmt};
use super::{Ctx, Result};
use crate::baml_codegen::{Expr as E, Item, Stmt as S, Ty as B};
use rustc_abi::FieldIdx;
use rustc_middle::ty::{self, Instance, InstanceKind, Ty, VtblEntry};

impl<'tcx> Ctx<'tcx> {
    /// The vtable entries of the trait object type `dyn_ty` for `self_ty`.
    pub fn vtable(&self, dyn_ty: Ty<'tcx>, self_ty: Ty<'tcx>) -> Result<&'tcx [VtblEntry<'tcx>]> {
        let ty::Dynamic(predicates, _) = dyn_ty.kind() else {
            return self.error(format!("`{dyn_ty}` is not a trait object"));
        };
        let Some(principal) = predicates.principal() else {
            return Ok(&[]);
        };
        let trait_ref = self.tcx.instantiate_bound_regions_with_erased(principal.with_self_ty(self.tcx, self_ty));
        let trait_ref = self.tcx.normalize_erasing_regions(self.env, ty::Unnormalized::new(trait_ref));
        Ok(self.tcx.vtable_entries(trait_ref))
    }

    /// A method's BAML parameter types without its receiver, and its result.
    fn method_ty(&mut self, method: Instance<'tcx>) -> Result<(Vec<B>, B)> {
        let (inputs, output) = signature(self, method)?;
        let mut params = Vec::new();
        for &input in inputs.iter().skip(1) {
            if !self.is_zst(input) {
                params.push(self.ty(input)?);
            }
        }
        Ok((params, self.ty(output)?))
    }

    pub fn dyn_class(&mut self, dyn_ty: Ty<'tcx>) -> Result<String> {
        let name = self.type_name(dyn_ty, "Dyn");
        if self.decls.contains_key(&name) {
            return Ok(name);
        }
        self.decls.insert(name.clone(), Item::Comment(String::new()));
        let fields = self.dyn_fields(dyn_ty).inspect_err(|_| {
            self.decls.remove(&name);
        })?;
        self.decls.insert(name.clone(), Item::Class(name.clone(), fields));
        Ok(name)
    }

    fn dyn_fields(&mut self, dyn_ty: Ty<'tcx>) -> Result<Vec<(String, B)>> {
        let mut fields = vec![("drop".to_string(), B::Function(vec![], Box::new(B::Void)))];
        for (i, entry) in self.vtable(dyn_ty, dyn_ty)?.iter().enumerate() {
            if let VtblEntry::Method(method) = entry {
                let (params, result) = self.method_ty(*method)?;
                fields.push((format!("m{i}"), B::Function(params, Box::new(result))));
            }
        }
        Ok(fields)
    }

    /// A placeholder trait object whose methods are never called.
    pub fn dyn_placeholder(&mut self, dyn_ty: Ty<'tcx>) -> Result<E> {
        let class = self.dyn_class(dyn_ty)?;
        let mut fields = Vec::new();
        for (name, ty) in self.dyn_fields(dyn_ty)? {
            let B::Function(params, result) = ty else { unreachable!("vtable fields are functions") };
            let params = params.into_iter().enumerate().map(|(i, p)| (format!("a{i}"), p)).collect();
            fields.push((name, E::Lambda(params, *result, vec![unreachable_stmt("uninitialized trait object")])));
        }
        Ok(E::Construct(class, fields))
    }

    /// The trait object of type `dyn_ty` for `value`, a pointer of type
    /// `source` to a `self_ty`.
    pub fn trait_object(&mut self, value: E, source: Ty<'tcx>, self_ty: Ty<'tcx>, dyn_ty: Ty<'tcx>) -> Result<E> {
        let class = self.dyn_class(dyn_ty)?;
        let glue = Instance::resolve_drop_glue(self.tcx, self_ty);
        let drop_body = if matches!(glue.def, InstanceKind::Shim(ty::ShimKind::DropGlue(_, None))) {
            vec![]
        } else {
            let pointer = Ty::new_mut_ptr(self.tcx, self_ty);
            let args = if self.is_zst(pointer) { vec![] } else { vec![self.convert_pointer(value.clone(), source, pointer)?] };
            let name = self.function(glue)?;
            vec![S::Eval(E::var(name).call(args))]
        };
        let mut fields = vec![("drop".to_string(), E::Lambda(vec![], B::Void, drop_body))];
        for (i, entry) in self.vtable(dyn_ty, self_ty)?.iter().enumerate() {
            let VtblEntry::Method(method) = entry else { continue };
            let (inputs, output) = signature(self, *method)?;
            let (receiver, rest) = inputs.split_first().ok_or("method without a receiver")?;
            let mut params = Vec::new();
            let mut args = Vec::new();
            if !self.is_zst(*receiver) {
                args.push(self.convert_pointer(value.clone(), source, *receiver)?);
            }
            for (j, &input) in rest.iter().enumerate() {
                if !self.is_zst(input) {
                    params.push((format!("a{j}"), self.ty(input)?));
                    args.push(E::var(format!("a{j}")));
                }
            }
            let call = E::var(self.function(*method)?).call(args);
            let result = self.ty(output)?;
            let body = if self.is_zst(output) { vec![S::Eval(call)] } else { vec![S::Return(call)] };
            fields.push((format!("m{i}"), E::Lambda(params, result, body)));
        }
        Ok(E::Construct(class, fields))
    }

    /// `value` of type `source` coerced to `target` (`CoerceUnsized`): a
    /// pointer to a sized value made a pointer to an unsized one, directly or
    /// inside smart pointer structs (`Arc<T>` to `Arc<dyn Trait>`).
    pub fn unsize(&mut self, value: E, source: Ty<'tcx>, target: Ty<'tcx>) -> Result<E> {
        if let (Some((from, mutable)), Some((to, _))) = (self.pointee(source), self.pointee(target)) {
            return self.unsize_pointee(value, source, from, to, mutable);
        }
        match (source.kind(), target.kind()) {
            (ty::Adt(def, _), ty::Adt(target_def, _)) if def == target_def && def.is_struct() => {
                let class = self.struct_class(target)?;
                let fields = self.unsize_fields(value, source, target, false, |cx, v, f, t| cx.unsize(v, f, t))?;
                Ok(E::Construct(class, fields))
            }
            _ => self.error(format!("unsize `{source}` to `{target}`")),
        }
    }

    fn unsize_pointee(&mut self, value: E, source: Ty<'tcx>, from: Ty<'tcx>, to: Ty<'tcx>, mutable: bool) -> Result<E> {
        match (from.kind(), to.kind()) {
            (ty::Dynamic(..), ty::Dynamic(..)) if self.same_repr(from, to) => Ok(value),
            (_, ty::Dynamic(..)) if from.is_sized(self.tcx, self.env) => self.trait_object(value, source, from, to),
            (ty::Array(element, n), ty::Slice(_)) => {
                let n = n.try_to_target_usize(self.tcx).ok_or("array length")?;
                let value = if self.is_zst(from) { E::Array(vec![]) } else { value };
                self.view(*element, value, E::Integer(0), E::Integer(u128::from(n)))
            }
            // A struct with an unsized last field (`ArcInner<dyn Trait>`): a
            // new object sharing the other fields, which must be objects so
            // that both views of the value see one copy of them.
            (ty::Adt(def, _), ty::Adt(target_def, _))
                if def == target_def && def.is_struct() && matches!(self.pointer(from, mutable), Pointer::Direct) =>
            {
                let class = self.struct_class(to)?;
                let fields = self.unsize_fields(value, from, to, true, |cx, v, f, t| {
                    let pointer = Ty::new_mut_ptr(cx.tcx, f);
                    let reference = cx.reference(v, f, mutable, false)?;
                    cx.unsize_pointee(reference, pointer, f, t, mutable)
                })?;
                Ok(E::Construct(class, fields))
            }
            _ => self.error(format!("unsize `{source}` to pointer to `{to}`")),
        }
    }

    /// The fields of struct `value` of type `from` as a `to`: equal fields
    /// carried over, the one that differs converted by `convert`. A `shared`
    /// struct keeps its old value, so the fields carried over must be
    /// objects.
    fn unsize_fields(
        &mut self,
        value: E,
        from: Ty<'tcx>,
        to: Ty<'tcx>,
        shared: bool,
        convert: impl Fn(&mut Self, E, Ty<'tcx>, Ty<'tcx>) -> Result<E>,
    ) -> Result<Vec<(String, E)>> {
        let froms = self.field_tys(from, None)?;
        let tos = self.field_tys(to, None)?;
        let mut fields = Vec::new();
        for (i, (f, t)) in froms.into_iter().zip(tos).enumerate() {
            let (f, t) = (self.strip_patterns(f), self.strip_patterns(t));
            if self.is_zst(t) {
                continue;
            }
            let field = FieldIdx::from_usize(i);
            let v = value.clone().field(self.field_name(from, None, field));
            let v = if f == t {
                if shared && !self.is_aggregate(f) {
                    return self.error(format!("unsize of `{from}` through its field of `{f}`"));
                }
                v
            } else {
                convert(self, v, f, t)?
            };
            fields.push((self.field_name(to, None, field), v));
        }
        Ok(fields)
    }

    /// Pointer `value` of type `from` as a `to` with the same referent: the
    /// receiver a vtable method takes. A by-value receiver is the referent.
    fn convert_pointer(&mut self, value: E, from: Ty<'tcx>, to: Ty<'tcx>) -> Result<E> {
        if self.same_repr(from, to) {
            return Ok(value);
        }
        let (pointee, mutable) = self.pointee(from).ok_or("receiver from a non-pointer")?;
        let read = |cx: &mut Self| match cx.pointer(pointee, mutable) {
            Pointer::Cell => value.clone().field("get").invoke(vec![]),
            _ => value.clone(),
        };
        if self.same_repr(pointee, to) {
            return Ok(read(self));
        }
        match self.pointee(to) {
            Some((target, target_mutable)) if self.same_repr(pointee, target) => {
                match (self.pointer(pointee, mutable), self.pointer(target, target_mutable)) {
                    (Pointer::Cell, Pointer::Direct) => Ok(read(self)),
                    // A shared pointer to a frozen value, through which
                    // nothing writes.
                    (Pointer::Direct, Pointer::Cell) if !mutable => {
                        let value = read(self);
                        self.reference(value, target, true, true)
                    }
                    _ => self.error(format!("receiver `{to}` from `{from}`")),
                }
            }
            _ => self.rewrap(value, from, to),
        }
    }
}
