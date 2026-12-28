//! Structural validation of a global-ID-addressed [`LinkedMirProgram`].

use std::ops::ControlFlow;

use baml_bcu::{
    Bounds, FuncId, FuncKey, IdSpace, LocalTypeDecl,
    mir::{
        CellId, MirFunctionBody, MirFunctionKind, Operand, Place, RuntimeTy, Rvalue, StatementKind,
        visit::{MirVisitor, PlaceUse},
    },
    validate_local_tables,
};
use baml_type::Literal;
use rustc_hash::FxHashSet;

use crate::types::{LinkedMirProgram, MirLinkError, PackageIdx, PackageKind};

/// Verify every global table range, package invariant, span, CFG edge, local
/// bound, inline scope acyclicity, and global ID reference in `program`.
pub(crate) fn validate_program(program: &LinkedMirProgram) -> Result<(), MirLinkError> {
    let validator = Validator { program };
    validator.validate()
}

fn fail(msg: impl Into<String>) -> MirLinkError {
    MirLinkError::ValidationFailed(msg.into())
}

struct Validator<'a> {
    program: &'a LinkedMirProgram,
}

impl Validator<'_> {
    fn validate(&self) -> Result<(), MirLinkError> {
        let p = self.program;
        if p.root_package.as_usize() >= p.packages.len() {
            return Err(fail(format!(
                "root_package {} out of bounds for {} packages",
                p.root_package.raw(),
                p.packages.len()
            )));
        }

        // 1. Validate package table, ranges, edges, and init hooks.
        let mut seen_languages = FxHashSet::default();
        let mut file_cursor = 0u32;
        let mut type_cursor = 0u32;
        let mut global_cursor = 0u32;
        let mut func_cursor = 0u32;
        let mut expected_inits = FxHashSet::default();

        for (i, pkg) in p.packages.iter().enumerate() {
            let expected_idx = PackageIdx::of(i);
            if pkg.idx != expected_idx {
                return Err(fail(format!(
                    "package at index {i} has mismatched idx {}",
                    pkg.idx.raw()
                )));
            }
            if let PackageKind::Language(lang) = pkg.kind
                && !seen_languages.insert(lang)
            {
                return Err(fail(format!("duplicate language package `{lang:?}`")));
            }
            let mut seen_edges = FxHashSet::default();
            for edge in &pkg.edges {
                if !seen_edges.insert(&edge.name) {
                    return Err(fail(format!(
                        "package `{}` has duplicate edge `{}`",
                        pkg.display_name, edge.name
                    )));
                }
                if edge.target.as_usize() >= p.packages.len() {
                    return Err(fail(format!(
                        "package `{}` edge `{}` target {} out of bounds",
                        pkg.display_name,
                        edge.name,
                        edge.target.raw()
                    )));
                }
            }

            Self::check_contiguous_range(
                &pkg.file_range,
                &mut file_cursor,
                &pkg.display_name,
                "file_range",
            )?;
            Self::check_contiguous_range(
                &pkg.type_def_range,
                &mut type_cursor,
                &pkg.display_name,
                "type_def_range",
            )?;
            Self::check_contiguous_range(
                &pkg.global_range,
                &mut global_cursor,
                &pkg.display_name,
                "global_range",
            )?;
            Self::check_contiguous_range(
                &pkg.func_range,
                &mut func_cursor,
                &pkg.display_name,
                "func_range",
            )?;

            for &(init_fn, target_global) in &pkg.global_init_order {
                if !pkg.func_range.contains(&init_fn.raw()) {
                    return Err(fail(format!(
                        "package `{}` global_init_order func {} outside {:?}",
                        pkg.display_name,
                        init_fn.raw(),
                        pkg.func_range
                    )));
                }
                if !pkg.global_range.contains(&target_global.raw()) {
                    return Err(fail(format!(
                        "package `{}` global_init_order global {} outside {:?}",
                        pkg.display_name,
                        target_global.raw(),
                        pkg.global_range
                    )));
                }
            }
            if let Some(init_fn) = pkg.init_func {
                if !pkg.func_range.contains(&init_fn.raw()) {
                    return Err(fail(format!(
                        "package `{}` init_func {} outside {:?}",
                        pkg.display_name,
                        init_fn.raw(),
                        pkg.func_range
                    )));
                }
                expected_inits.insert(expected_idx);
            }
            if let Some(test_init) = pkg.test_init
                && !pkg.func_range.contains(&test_init.raw())
            {
                return Err(fail(format!(
                    "package `{}` test_init {} outside {:?}",
                    pkg.display_name,
                    test_init.raw(),
                    pkg.func_range
                )));
            }
        }

        if file_cursor as usize != p.files.len() {
            return Err(fail(format!(
                "file_ranges end at {file_cursor} != files.len() {}",
                p.files.len()
            )));
        }
        if type_cursor as usize != p.type_defs.len() {
            return Err(fail(format!(
                "type_def_ranges end at {type_cursor} != type_defs.len() {}",
                p.type_defs.len()
            )));
        }
        for &(wk, tid) in &p.well_known_types {
            if tid.as_usize() >= p.type_defs.len() {
                return Err(fail(format!(
                    "well_known_types[{wk:?}] TypeDefId({}) out of bounds for {} type_defs",
                    tid.raw(),
                    p.type_defs.len()
                )));
            }
        }
        if global_cursor as usize != p.globals.len() {
            return Err(fail(format!(
                "global_ranges end at {global_cursor} != globals.len() {}",
                p.globals.len()
            )));
        }
        if func_cursor as usize != p.funcs.len() {
            return Err(fail(format!(
                "func_ranges end at {func_cursor} != funcs.len() {}",
                p.funcs.len()
            )));
        }

        // Verify ownership tags on global tables match ranges.
        for (i, file) in p.files.iter().enumerate() {
            let owner = file.package;
            let raw = u32::try_from(i).expect("fits u32");
            if owner.as_usize() >= p.packages.len() || !p.package(owner).file_range.contains(&raw) {
                return Err(fail(format!(
                    "file {i} owner {} does not own range containing {i}",
                    owner.raw()
                )));
            }
        }
        for (i, (owner, _)) in p.type_defs.iter().enumerate() {
            let raw = u32::try_from(i).expect("fits u32");
            if owner.as_usize() >= p.packages.len()
                || !p.package(*owner).type_def_range.contains(&raw)
            {
                return Err(fail(format!(
                    "type_def {i} owner {} does not own range containing {i}",
                    owner.raw()
                )));
            }
        }
        for (i, (owner, _)) in p.globals.iter().enumerate() {
            let raw = u32::try_from(i).expect("fits u32");
            if owner.as_usize() >= p.packages.len()
                || !p.package(*owner).global_range.contains(&raw)
            {
                return Err(fail(format!(
                    "global {i} owner {} does not own range containing {i}",
                    owner.raw()
                )));
            }
        }
        for (i, (owner, _)) in p.funcs.iter().enumerate() {
            let raw = u32::try_from(i).expect("fits u32");
            if owner.as_usize() >= p.packages.len() || !p.package(*owner).func_range.contains(&raw)
            {
                return Err(fail(format!(
                    "func {i} owner {} does not own range containing {i}",
                    owner.raw()
                )));
            }
        }

        // Verify `init_order`.
        let mut seen_inits = FxHashSet::default();
        for &pkg in &p.init_order {
            if pkg.as_usize() >= p.packages.len() {
                return Err(fail(format!(
                    "init_order contains out-of-bounds package {}",
                    pkg.raw()
                )));
            }
            if !seen_inits.insert(pkg) {
                return Err(fail(format!(
                    "init_order contains duplicate package {}",
                    pkg.raw()
                )));
            }
            if !expected_inits.contains(&pkg) {
                return Err(fail(format!(
                    "init_order contains package {} which has no init_func",
                    pkg.raw()
                )));
            }
        }
        if seen_inits.len() != expected_inits.len() {
            return Err(fail(format!(
                "init_order has {} entries but {} packages have init_func",
                seen_inits.len(),
                expected_inits.len()
            )));
        }

        for (idx, (owner, _)) in p.impl_rules.iter().enumerate() {
            if owner.as_usize() >= p.packages.len() {
                return Err(fail(format!(
                    "impl_rule {idx} has out-of-bounds owner {}",
                    owner.raw()
                )));
            }
        }
        validate_local_tables(
            p,
            p.type_defs.iter().map(|(_, def)| def),
            p.globals.iter().map(|(_, global)| global),
            p.funcs.iter().map(|(_, func)| func),
            p.impl_rules.iter().map(|(_, rule)| rule),
        )
        .map_err(MirLinkError::InvalidProgram)?;

        self.validate_field_projections()
    }

    /// Verify every `Place::Field` projection across all linked MIR bodies
    /// (including nested lambdas, even under builtin parents) is in-bounds on
    /// its base `Tuple`/`Class` and that plain `Use` assignments involving a
    /// `Place::Field` never cross provably-disjoint concrete types (catching
    /// alias-expansion / field-index bugs like `PORT-22` at link time instead
    /// of letting them compile into runtime memory corruption).
    fn validate_field_projections(&self) -> Result<(), MirLinkError> {
        for (func_idx, (_, func)) in self.program.funcs.iter().enumerate() {
            self.validate_function_field_projections(func_idx, &func.key, &func.body)?;
        }
        Ok(())
    }

    fn validate_function_field_projections(
        &self,
        func_idx: usize,
        key: &FuncKey,
        mir_func: &baml_bcu::mir::MirFunction,
    ) -> Result<(), MirLinkError> {
        if let MirFunctionKind::Bytecode(body) = &mir_func.kind {
            let mut visitor = FieldProjectionValidator {
                program: self.program,
                func_idx,
                key,
                body,
                bb: 0,
            };
            for block in &body.blocks {
                visitor.bb = block.id.0;
                if let ControlFlow::Break(err) = visitor.visit_block(block) {
                    return Err(err);
                }
            }
        }
        for lambda in &mir_func.lambdas {
            self.validate_function_field_projections(func_idx, key, lambda)?;
        }
        Ok(())
    }

    fn check_contiguous_range(
        range: &std::ops::Range<u32>,
        cursor: &mut u32,
        pkg_name: &baml_base::Name,
        label: &str,
    ) -> Result<(), MirLinkError> {
        if range.start != *cursor || range.start > range.end {
            return Err(fail(format!(
                "package `{pkg_name}` has non-contiguous {label} {range:?} (expected start {cursor})"
            )));
        }
        *cursor = range.end;
        Ok(())
    }
}

impl IdSpace for LinkedMirProgram {
    fn type_defs(&self) -> Bounds {
        Bounds::all_local(self.type_defs.len())
    }

    fn globals(&self) -> Bounds {
        Bounds::all_local(self.globals.len())
    }

    fn funcs(&self) -> Bounds {
        Bounds::all_local(self.funcs.len())
    }

    fn files(&self) -> usize {
        self.files.len()
    }

    fn dep_slots(&self) -> usize {
        self.packages.len()
    }

    fn func_key(&self, id: FuncId) -> &FuncKey {
        &self.func(id).1.key
    }
}

struct FieldProjectionValidator<'a> {
    program: &'a LinkedMirProgram,
    func_idx: usize,
    key: &'a FuncKey,
    body: &'a MirFunctionBody,
    bb: usize,
}

impl FieldProjectionValidator<'_> {
    /// Recursively validates every `Place::Field` inside `place` and returns
    /// its static `RuntimeTy` when determinable without generic substitution.
    fn validate_place_fields(&self, place: &Place) -> Result<Option<RuntimeTy>, MirLinkError> {
        match place {
            Place::Local(local) | Place::Deref(CellId::Local(local)) => {
                Ok(self.body.locals.get(local.0).map(|decl| decl.ty.clone()))
            }
            Place::Deref(CellId::Capture(cap)) => {
                Ok(self.body.captures.get(*cap).cloned().flatten())
            }
            Place::Capture(_) => Ok(None),
            Place::Index { base, .. } => {
                let base_ty = self.validate_place_fields(base)?;
                Ok(match base_ty.as_ref() {
                    Some(RuntimeTy::List(elem)) => Some((**elem).clone()),
                    Some(RuntimeTy::Map { value, .. }) => Some((**value).clone()),
                    Some(RuntimeTy::Uint8Array) => Some(RuntimeTy::Int),
                    _ => None,
                })
            }
            Place::Field { base, field } => {
                let Some(base_ty) = self.validate_place_fields(base)? else {
                    return Ok(None);
                };
                match base_ty.strip_null() {
                    RuntimeTy::Tuple(elements) => {
                        let Some(elem_ty) = elements.get(*field) else {
                            return Err(fail(format!(
                                "func #{} ({:?}) bb{}: tuple Place::Field index {field} out of bounds for tuple of arity {}",
                                self.func_idx,
                                self.key,
                                self.bb,
                                elements.len()
                            )));
                        };
                        Ok(Some(elem_ty.clone()))
                    }
                    RuntimeTy::Class(class_id, args) => {
                        let Some((_, td)) = self.program.type_defs.get(class_id.as_usize()) else {
                            return Err(fail(format!(
                                "func #{} ({:?}) bb{}: Place::Field on unknown TypeDefId({})",
                                self.func_idx,
                                self.key,
                                self.bb,
                                class_id.raw()
                            )));
                        };
                        let LocalTypeDecl::Class(class_decl) = &td.decl else {
                            return Err(fail(format!(
                                "func #{} ({:?}) bb{}: Place::Field index {field} on non-class TypeDefId({})",
                                self.func_idx,
                                self.key,
                                self.bb,
                                class_id.raw()
                            )));
                        };
                        let Some(field_decl) = class_decl.fields.get(*field) else {
                            return Err(fail(format!(
                                "func #{} ({:?}) bb{}: class `{}` Place::Field index {field} out of bounds for {} field(s)",
                                self.func_idx,
                                self.key,
                                self.bb,
                                td.name,
                                class_decl.fields.len()
                            )));
                        };
                        // Return the declared field type when non-generic; for
                        // generic classes, avoid false positives on uninstantiated TypeVars.
                        if args.is_empty() && class_decl.generic_param_count == 0 {
                            Ok(Some(field_decl.ty.clone()))
                        } else {
                            Ok(None)
                        }
                    }
                    // Dynamic/polymorphic/abstract bases cannot be statically rejected here.
                    RuntimeTy::Unknown
                    | RuntimeTy::Never
                    | RuntimeTy::Union(_)
                    | RuntimeTy::Interface(_, _, _)
                    | RuntimeTy::TypeVar(_)
                    | RuntimeTy::AssociatedTypeProjection { .. }
                    | RuntimeTy::TypeAlias(_) => Ok(None),
                    other => Err(fail(format!(
                        "func #{} ({:?}) bb{}: Place::Field index {field} on non-aggregate type `{other:?}`",
                        self.func_idx, self.key, self.bb
                    ))),
                }
            }
        }
    }
}

impl<'a> MirVisitor<'a, MirLinkError> for FieldProjectionValidator<'a> {
    fn visit_statement_kind(&mut self, kind: &'a StatementKind) -> ControlFlow<MirLinkError> {
        if let StatementKind::Assign {
            destination,
            value: Rvalue::Use(Operand::Copy(src) | Operand::Move(src)),
        } = kind
            && (place_has_field(destination) || place_has_field(src))
        {
            let dst_ty = match self.validate_place_fields(destination) {
                Ok(ty) => ty,
                Err(err) => return ControlFlow::Break(err),
            };
            let src_ty = match self.validate_place_fields(src) {
                Ok(ty) => ty,
                Err(err) => return ControlFlow::Break(err),
            };
            if let (Some(dst_ty), Some(src_ty)) = (dst_ty.as_ref(), src_ty.as_ref())
                && definitely_disjoint_ground_types(dst_ty, src_ty)
            {
                return ControlFlow::Break(fail(format!(
                    "func #{} ({:?}) bb{}: field projection assignment crosses disjoint types: `{src_ty:?}` -> `{dst_ty:?}`",
                    self.func_idx, self.key, self.bb
                )));
            }
        }
        self.super_statement_kind(kind)
    }

    fn visit_place(&mut self, place: &'a Place, use_: PlaceUse) -> ControlFlow<MirLinkError> {
        if place_has_field(place)
            && let Err(err) = self.validate_place_fields(place)
        {
            return ControlFlow::Break(err);
        }
        self.super_place(place, use_)
    }
}

fn place_has_field(place: &Place) -> bool {
    match place {
        Place::Field { .. } => true,
        Place::Index { base, .. } => place_has_field(base),
        Place::Local(_) | Place::Capture(_) | Place::Deref(_) => false,
    }
}

/// Conservative ground-type disjointness check for `Place::Field` `Use`
/// assignments. Returns `true` ONLY when both types are concrete, non-polymorphic
/// runtime types whose runtime representations can never inhabit the same value.
fn definitely_disjoint_ground_types(a: &RuntimeTy, b: &RuntimeTy) -> bool {
    use RuntimeTy as T;

    enum GroundHead<'a> {
        Int,
        Bigint,
        Float,
        String,
        Bool,
        Null,
        Uint8Array,
        Class(baml_bcu::TypeDefId),
        Enum(baml_bcu::TypeDefId),
        List,
        Map,
        Tuple(usize),
        Function,
        Future,
        Resource,
        PromptAst,
        Literal(&'a Literal),
        EnumVariant(baml_bcu::TypeDefId, &'a baml_base::Name),
    }

    // Exhaustive over all `RuntimeTy` variants so newly added types never
    // silently fall into a catch-all and report false-positive disjointness.
    fn ground_head(ty: &RuntimeTy) -> Option<GroundHead<'_>> {
        match ty {
            T::Int => Some(GroundHead::Int),
            T::Bigint => Some(GroundHead::Bigint),
            T::Float => Some(GroundHead::Float),
            T::String => Some(GroundHead::String),
            T::Bool => Some(GroundHead::Bool),
            T::Null => Some(GroundHead::Null),
            T::Uint8Array => Some(GroundHead::Uint8Array),
            T::Class(id, _) => Some(GroundHead::Class(*id)),
            T::Enum(id) => Some(GroundHead::Enum(*id)),
            T::EnumVariant(id, variant) => Some(GroundHead::EnumVariant(*id, variant)),
            T::List(_) => Some(GroundHead::List),
            T::Map { .. } => Some(GroundHead::Map),
            T::Tuple(elems) => Some(GroundHead::Tuple(elems.len())),
            T::Function { .. } => Some(GroundHead::Function),
            T::Future(_, _) => Some(GroundHead::Future),
            T::Resource => Some(GroundHead::Resource),
            T::PromptAst => Some(GroundHead::PromptAst),
            T::Literal(lit, _) => Some(GroundHead::Literal(lit)),
            T::Unknown
            | T::Never
            | T::Union(_)
            | T::Interface(_, _, _)
            | T::TypeVar(_)
            | T::AssociatedTypeProjection { .. }
            | T::TypeAlias(_)
            | T::Type => None,
        }
    }

    let (Some(ha), Some(hb)) = (ground_head(a), ground_head(b)) else {
        return false;
    };

    match (ha, hb) {
        (GroundHead::Int, GroundHead::Int | GroundHead::Literal(Literal::Int(_)))
        | (GroundHead::Literal(Literal::Int(_)), GroundHead::Int)
        | (GroundHead::Float, GroundHead::Float | GroundHead::Literal(Literal::Float(_)))
        | (GroundHead::Literal(Literal::Float(_)), GroundHead::Float)
        | (GroundHead::String, GroundHead::String | GroundHead::Literal(Literal::String(_)))
        | (GroundHead::Literal(Literal::String(_)), GroundHead::String)
        | (GroundHead::Bool, GroundHead::Bool | GroundHead::Literal(Literal::Bool(_)))
        | (GroundHead::Literal(Literal::Bool(_)), GroundHead::Bool)
        | (GroundHead::Bigint, GroundHead::Bigint | GroundHead::Literal(Literal::Bigint(_)))
        | (GroundHead::Literal(Literal::Bigint(_)), GroundHead::Bigint)
        | (GroundHead::Null, GroundHead::Null)
        | (GroundHead::Uint8Array, GroundHead::Uint8Array)
        | (GroundHead::Function, GroundHead::Function)
        | (GroundHead::Future, GroundHead::Future)
        | (GroundHead::Resource, GroundHead::Resource)
        | (GroundHead::PromptAst, GroundHead::PromptAst)
        | (GroundHead::List, GroundHead::List)
        | (GroundHead::Map, GroundHead::Map) => false,
        (GroundHead::Literal(Literal::Float(fa)), GroundHead::Literal(Literal::Float(fb))) => {
            let norm_bits = |v: f64| {
                if v.is_nan() {
                    f64::NAN.to_bits()
                } else if v.to_bits() == (-0.0f64).to_bits() {
                    0.0f64.to_bits()
                } else {
                    v.to_bits()
                }
            };
            match (fa.parse::<f64>(), fb.parse::<f64>()) {
                (Ok(va), Ok(vb)) => norm_bits(va) != norm_bits(vb),
                _ => false,
            }
        }
        (GroundHead::Literal(la), GroundHead::Literal(lb)) => la != lb,
        (GroundHead::Class(ca), GroundHead::Class(cb)) => ca != cb,
        (GroundHead::Enum(ea) | GroundHead::EnumVariant(ea, _), GroundHead::Enum(eb))
        | (GroundHead::Enum(ea), GroundHead::EnumVariant(eb, _)) => ea != eb,
        (GroundHead::EnumVariant(ea, va), GroundHead::EnumVariant(eb, vb)) => ea != eb || va != vb,
        (GroundHead::Tuple(la), GroundHead::Tuple(lb)) => la != lb,
        _ => true,
    }
}

#[cfg(test)]
mod disjoint_tests {
    use super::*;

    #[test]
    fn float_literals_compare_numerically_not_by_spelling() {
        let flt = |s: &str| {
            RuntimeTy::Literal(Literal::Float(s.to_string()), baml_type::Freshness::Fresh)
        };
        assert!(!definitely_disjoint_ground_types(&flt("1.0"), &flt("1.00")));
        assert!(!definitely_disjoint_ground_types(&flt("-0.0"), &flt("0.0")));
        assert!(!definitely_disjoint_ground_types(
            &flt("1e2"),
            &flt("100.0")
        ));
        assert!(definitely_disjoint_ground_types(&flt("1.0"), &flt("2.0")));
    }
}
