//! Rust types to BAML types (DESIGN.md section 5).
//!
//! - Zero-sized and uninhabited types have no BAML value: locals, fields and
//!   parameters of those types are omitted, and their values are `null`.
//! - Aggregates (structs, tuples, closures, enum variants) are classes, so a
//!   Rust place of aggregate type is a BAML object that is mutated in place.
//! - A reference is the referent itself when that aliases faithfully (an
//!   aggregate or array object, or a frozen value), a view for slices, and a
//!   get/set pointer object otherwise.

use super::{Ctx, Result};
use crate::baml_codegen::{Expr as E, Item, Ty as B};
use rustc_abi::{FieldIdx, VariantIdx};
use rustc_middle::ty::{self, Ty, TypeFoldable, TypeFolder, TypeSuperFoldable};

/// How a reference or raw pointer is represented.
pub enum Pointer<'tcx> {
    /// The referent's own BAML value: an object, an array, or a frozen copy.
    Direct,
    /// `{base, start, len}` over the element array.
    View(Ty<'tcx>),
    /// `{get, set}` closures over the place.
    Cell,
}

/// A std type whose internals are raw pointers, represented by a BAML value
/// instead of its fields. Only leaf functions (`leaf.rs`) see inside it.
#[derive(Clone, Copy)]
pub enum Mapped<'tcx> {
    /// `Vec<T>` and `VecDeque<T>`: the element array itself, front first.
    Array(Ty<'tcx>),
    /// A slice iterator: a view of the elements not yet yielded. A `Drain`
    /// is one over the elements it took out of its `Vec`.
    Cursor(Ty<'tcx>),
    /// `fmt::Arguments`: the template bytes and the arguments (`fmt.rs`).
    Arguments,
    /// `fmt::rt::Argument`: a formatting function bound to its value, or a
    /// count.
    Argument,
    /// `std`'s `Once`: its state alone (`sync.rs`).
    Once,
    /// `BTreeMap<K, V>`: its entries in key order (`collections.rs`).
    Sorted(Ty<'tcx>, Ty<'tcx>),
    /// A `BTreeMap` iterator: a view of the entries not yet yielded.
    Entries(Ty<'tcx>, Ty<'tcx>),
    /// `btree_map::VacantEntry`: the entries, the index the key goes in at,
    /// and the key.
    Vacant(Ty<'tcx>, Ty<'tcx>),
    /// `btree_map::OccupiedEntry`: the entries and the entry's index.
    Occupied(Ty<'tcx>, Ty<'tcx>),
    /// hashbrown's `RawTable<T>`, under `HashMap` and `HashSet`: its slots
    /// in insertion order and an index from hash to slots
    /// (`collections.rs`).
    Table(Ty<'tcx>),
    /// hashbrown's `Bucket<T>`: a table and a slot.
    Bucket(Ty<'tcx>),
    /// hashbrown's `RawIter`, `RawIntoIter` and `RawDrain`: a table and the
    /// slots not yet yielded.
    RawIter(Ty<'tcx>),
}

/// Replaces pattern types (`pattern_type!(usize is 1..)`, the non-null raw
/// pointer inside `NonNull`) with their base types: the pattern only narrows
/// the valid values, which the lowered code never needs.
struct StripPatterns<'tcx>(ty::TyCtxt<'tcx>);

impl<'tcx> TypeFolder<ty::TyCtxt<'tcx>> for StripPatterns<'tcx> {
    fn cx(&self) -> ty::TyCtxt<'tcx> {
        self.0
    }

    fn fold_ty(&mut self, t: Ty<'tcx>) -> Ty<'tcx> {
        match t.kind() {
            ty::Pat(base, _) => base.fold_with(self),
            _ => t.super_fold_with(self),
        }
    }
}

impl<'tcx> Ctx<'tcx> {
    pub fn strip_patterns<T: TypeFoldable<ty::TyCtxt<'tcx>>>(&self, v: T) -> T {
        v.fold_with(&mut StripPatterns(self.tcx))
    }

    /// The single non-zero-sized field of a struct or tuple: its name and
    /// type. Such a wrapper has its field's layout, so transmutes and
    /// pointer casts pass through it.
    pub fn newtype_field(&self, t: Ty<'tcx>) -> Option<(String, Ty<'tcx>)> {
        let t = self.peel(t);
        if !matches!(t.kind(), ty::Adt(def, _) if def.is_struct()) && !matches!(t.kind(), ty::Tuple(_)) {
            return None;
        }
        let mut found = None;
        for (i, field) in self.field_tys(t, None).ok()?.into_iter().enumerate() {
            if self.is_zst(field) {
                continue;
            }
            if found.is_some() {
                return None;
            }
            found = Some((self.field_name(t, None, FieldIdx::from_usize(i)), field));
        }
        found
    }

    /// `crate::path::Item`, independent of re-exports and visibility.
    pub fn path_key(&self, id: rustc_span::def_id::DefId) -> String {
        format!("{}{}", self.tcx.crate_name(id.krate), self.tcx.def_path(id).to_string_no_crate_verbose())
    }

    pub fn mapped(&self, t: Ty<'tcx>) -> Option<Mapped<'tcx>> {
        let ty::Adt(def, args) = t.kind() else {
            return None;
        };
        match self.path_key(def.did()).as_str() {
            "alloc::vec::Vec" | "alloc::collections::vec_deque::VecDeque" => Some(Mapped::Array(args.types().next()?)),
            "core::slice::iter::Iter"
            | "core::slice::iter::IterMut"
            | "alloc::vec::into_iter::IntoIter"
            | "alloc::vec::drain::Drain"
            | "alloc::collections::vec_deque::drain::Drain" => {
                Some(Mapped::Cursor(args.types().next()?))
            }
            "core::fmt::Arguments" => Some(Mapped::Arguments),
            "core::fmt::rt::Argument" => Some(Mapped::Argument),
            "std::sys::sync::once::queue::Once" | "std::sys::sync::once::futex::Once" => Some(Mapped::Once),
            "hashbrown::raw::RawTable" => Some(Mapped::Table(args.type_at(0))),
            "hashbrown::raw::Bucket" => Some(Mapped::Bucket(args.type_at(0))),
            "hashbrown::raw::RawIter" | "hashbrown::raw::RawIntoIter" | "hashbrown::raw::RawDrain" => {
                Some(Mapped::RawIter(args.type_at(0)))
            }
            path => {
                let (k, v) = match path {
                    "alloc::collections::btree::map::BTreeMap"
                    | "alloc::collections::btree::map::Iter"
                    | "alloc::collections::btree::map::IterMut"
                    | "alloc::collections::btree::map::IntoIter"
                    | "alloc::collections::btree::map::Range"
                    | "alloc::collections::btree::map::RangeMut"
                    | "alloc::collections::btree::map::entry::VacantEntry"
                    | "alloc::collections::btree::map::entry::OccupiedEntry" => {
                        let types: Vec<Ty<'tcx>> = args.types().collect();
                        (*types.first()?, *types.get(1)?)
                    }
                    _ => return None,
                };
                Some(match path {
                    "alloc::collections::btree::map::BTreeMap" => Mapped::Sorted(k, v),
                    "alloc::collections::btree::map::entry::VacantEntry" => Mapped::Vacant(k, v),
                    "alloc::collections::btree::map::entry::OccupiedEntry" => Mapped::Occupied(k, v),
                    _ => Mapped::Entries(k, v),
                })
            }
        }
    }

    /// The type a wrapper is represented as: a union's one field that is
    /// not zero-sized, `ManuallyDrop<T>`'s `T` (so `MaybeUninit<T>` is a
    /// `T`), and an unsized struct's one field (`Path` over `OsStr` over
    /// `[u8]`, so `&Path` is a slice view), and an encoding's value
    /// (`encoded`). Other types are themselves.
    pub fn peel(&self, t: Ty<'tcx>) -> Ty<'tcx> {
        match self.transparent(t).or_else(|| self.encoded(t)) {
            Some(inner) => self.peel(inner),
            None => t,
        }
    }

    /// The type of the value a std type packs into a tagged pointer, which
    /// it is represented as. Only leaf functions see the encoding's fields.
    /// `io::Error`'s `Repr` is the `ErrorData` its `into_data` returns,
    /// which is what it is on targets without the bit-packed encoding.
    pub fn encoded(&self, t: Ty<'tcx>) -> Option<Ty<'tcx>> {
        let ty::Adt(def, _) = t.kind() else {
            return None;
        };
        if self.path_key(def.did()) != "core::io::error::repr::Repr" {
            return None;
        }
        let into_data = self
            .tcx
            .inherent_impls(def.did())
            .iter()
            .flat_map(|&i| self.tcx.associated_item_def_ids(i).iter().copied())
            .find(|&id| self.tcx.item_name(id).as_str() == "into_data")?;
        let sig = self.tcx.fn_sig(into_data).instantiate_identity().skip_normalization();
        Some(self.tcx.instantiate_bound_regions_with_erased(sig).output())
    }

    /// The type of the field a wrapper `peel` sees through, whose field
    /// projections are the wrapper itself.
    pub fn transparent(&self, t: Ty<'tcx>) -> Option<Ty<'tcx>> {
        if let Some((_, payload)) = self.union_payload(t) {
            return Some(payload);
        }
        match t.kind() {
            ty::Adt(def, args) if self.path_key(def.did()) == "core::mem::manually_drop::ManuallyDrop" => {
                Some(args.type_at(0))
            }
            ty::Adt(def, _) if def.is_struct() && !t.is_sized(self.tcx, self.env) => {
                let fields = self.field_tys(t, None).ok()?;
                let mut sized = fields.iter().filter(|&&f| !self.is_zst(f));
                let only = *sized.next()?;
                (sized.next().is_none() && fields.last() == Some(&only)).then_some(only)
            }
            _ => None,
        }
    }

    pub fn union_payload(&self, t: Ty<'tcx>) -> Option<(FieldIdx, Ty<'tcx>)> {
        let ty::Adt(def, args) = t.kind() else {
            return None;
        };
        if !def.is_union() {
            return None;
        }
        let mut found = None;
        for (i, field) in def.non_enum_variant().fields.iter_enumerated() {
            let field_ty = self.strip_patterns(self.tcx.normalize_erasing_regions(self.env, field.ty(self.tcx, args)));
            if self.is_zst(field_ty) {
                continue;
            }
            if found.is_some() {
                return None;
            }
            found = Some((i, field_ty));
        }
        found
    }

    pub fn is_zst(&self, t: Ty<'tcx>) -> bool {
        if t.is_never() {
            return true;
        }
        if let Ok(layout) = self.tcx.layout_of(self.env.as_query_input(t))
            && (layout.is_zst() || layout.is_uninhabited())
        {
            return true;
        }
        if let Some(value) = self.encoded(t) {
            return self.is_zst(value);
        }
        // Values that carry no data in BAML: pointers to zero-sized values
        // (their address is never observed) and structs of such fields.
        match t.kind() {
            ty::RawPtr(pointee, _) | ty::Ref(_, pointee, _) => pointee.is_sized(self.tcx, self.env) && self.is_zst(*pointee),
            ty::Adt(def, _) if def.is_struct() && self.mapped(t).is_none() && !t.is_box() => {
                self.field_tys(t, None).is_ok_and(|fields| fields.into_iter().all(|f| self.is_zst(f)))
            }
            ty::Tuple(items) => items.iter().all(|f| self.is_zst(f)),
            ty::Array(element, _) => self.is_zst(*element),
            _ => false,
        }
    }

    /// Aggregates are BAML objects: a `&mut` to one is the object itself.
    pub fn is_aggregate(&self, t: Ty<'tcx>) -> bool {
        let t = self.peel(t);
        matches!(
            t.kind(),
            ty::Adt(..) | ty::Tuple(_) | ty::Closure(..) | ty::Array(..)
        ) && !self.is_box(t)
    }

    pub fn is_box(&self, t: Ty<'tcx>) -> bool {
        t.is_box()
    }

    pub fn pointer(&self, pointee: Ty<'tcx>, mutable: bool) -> Pointer<'tcx> {
        let pointee = self.peel(pointee);
        match pointee.kind() {
            _ if self.is_zst(pointee) => Pointer::Direct,
            ty::Slice(element) => Pointer::View(*element),
            ty::Str => Pointer::View(self.tcx.types.u8),
            ty::Dynamic(..) => Pointer::Direct,
            // A variant is a different object, so writing a whole enum
            // through a pointer replaces the value in its place.
            ty::Adt(def, _) if def.is_enum() && self.mapped(pointee).is_none() => {
                if !mutable && pointee.is_freeze(self.tcx, self.env) {
                    Pointer::Direct
                } else {
                    Pointer::Cell
                }
            }
            _ if self.is_aggregate(pointee) => Pointer::Direct,
            _ if !mutable && pointee.is_freeze(self.tcx, self.env) => Pointer::Direct,
            _ => Pointer::Cell,
        }
    }

    /// The pointee and mutability of a reference, raw pointer or `Box`.
    pub fn pointee(&self, t: Ty<'tcx>) -> Option<(Ty<'tcx>, bool)> {
        match t.kind() {
            ty::Ref(_, pointee, m) => Some((*pointee, m.is_mut())),
            ty::RawPtr(pointee, _) => Some((*pointee, true)),
            _ if t.is_box() => Some((t.expect_boxed_ty(), true)),
            _ => None,
        }
    }

    pub fn ty(&mut self, t: Ty<'tcx>) -> Result<B> {
        if self.is_zst(t) {
            return Ok(B::Void);
        }
        let t = self.peel(t);
        Ok(match t.kind() {
            ty::Bool => B::Bool,
            ty::Int(_) | ty::Uint(_) | ty::Char => B::Int,
            ty::Float(_) => B::Float,
            ty::Array(element, _) => B::Array(Box::new(self.ty(*element)?)),
            // An unsized tail (`ArcInner<str>`'s data) is a view, as a
            // pointer to it is.
            ty::Slice(element) => B::Named(self.view_class(*element)?),
            ty::Str => B::Named(self.view_class(self.tcx.types.u8)?),
            ty::FnPtr(..) => {
                let sig = self.tcx.instantiate_bound_regions_with_erased(t.fn_sig(self.tcx));
                let mut params = Vec::new();
                for input in sig.inputs() {
                    if !self.is_zst(*input) {
                        params.push(self.ty(*input)?);
                    }
                }
                B::Function(params, Box::new(self.ty(sig.output())?))
            }
            _ if let Some((pointee, mutable)) = self.pointee(t) => {
                match self.pointer(pointee, mutable) {
                    Pointer::Direct => self.ty(pointee)?,
                    Pointer::View(element) => B::Named(self.view_class(element)?),
                    Pointer::Cell => B::Named(self.cell_class(pointee)?),
                }
            }
            _ if let Some(mapped) = self.mapped(t) => match mapped {
                Mapped::Array(element) => B::Array(Box::new(self.ty(element)?)),
                Mapped::Cursor(element) => B::Named(self.view_class(element)?),
                Mapped::Arguments => B::Named(self.arguments_class()?),
                Mapped::Argument => B::Named(self.argument_class()?),
                Mapped::Once => B::Named(self.once_class()),
                Mapped::Sorted(k, v) => self.entries_ty(k, v)?,
                Mapped::Entries(k, v) => B::Named(self.entries_view_class(k, v)?),
                Mapped::Vacant(k, v) => B::Named(self.vacant_class(k, v)?),
                Mapped::Occupied(k, v) => B::Named(self.occupied_class(k, v)?),
                Mapped::Table(t) => B::Named(self.table_class(t)?),
                Mapped::Bucket(t) => B::Named(self.bucket_class(t)?),
                Mapped::RawIter(t) => B::Named(self.raw_iter_class(t)?),
            },
            ty::Dynamic(..) => B::Named(self.dyn_class(t)?),
            ty::Adt(def, _) if def.is_enum() => B::Named(self.enum_alias(t)?),
            ty::Adt(def, _) if def.is_struct() || def.is_union() => B::Named(self.struct_class(t)?),
            ty::Tuple(_) | ty::Closure(..) => B::Named(self.struct_class(t)?),
            _ => return self.error(format!("unsupported type `{t}`")),
        })
    }

    pub fn same_repr(&mut self, a: Ty<'tcx>, b: Ty<'tcx>) -> bool {
        match (self.ty(a), self.ty(b)) {
            (Ok(a), Ok(b)) => a.to_string() == b.to_string(),
            _ => false,
        }
    }

    /// `value` of type `from` as a `to`, where the two differ only by
    /// single-field wrappers around one representation.
    pub fn rewrap(&mut self, value: E, from: Ty<'tcx>, to: Ty<'tcx>) -> Result<E> {
        let mut targets = vec![to];
        while let Some((_, inner)) = self.newtype_field(*targets.last().unwrap()) {
            targets.push(inner);
        }
        let (mut value, mut current) = (value, from);
        loop {
            if let Some(depth) = targets.iter().position(|&t| self.same_repr(current, t)) {
                for &outer in targets[..depth].iter().rev() {
                    let (name, _) = self.newtype_field(outer).ok_or("wrapper")?;
                    value = E::Construct(self.struct_class(outer)?, vec![(name, value)]);
                }
                return Ok(value);
            }
            let Some((name, inner)) = self.newtype_field(current) else {
                return self.error(format!("`{from}` and `{to}` have different representations"));
            };
            value = value.field(name);
            current = inner;
        }
    }

    /// The field types of an aggregate or enum variant, by Rust field index.
    pub fn field_tys(&self, t: Ty<'tcx>, variant: Option<VariantIdx>) -> Result<Vec<Ty<'tcx>>> {
        if self.mapped(t).is_some() {
            return self.error(format!("internals of `{t}`, which only leaf functions see"));
        }
        Ok(match t.kind() {
            ty::Tuple(items) => items.iter().collect(),
            ty::Closure(_, args) => args.as_closure().upvar_tys().iter().collect(),
            ty::Adt(def, args) => {
                let variant = &def.variants()[variant.unwrap_or(VariantIdx::ZERO)];
                variant
                    .fields
                    .iter()
                    .map(|f| {
                        self.strip_patterns(
                            self.tcx
                                .normalize_erasing_regions(self.env, f.ty(self.tcx, args)),
                        )
                    })
                    .collect()
            }
            _ => return self.error(format!("fields of non-aggregate `{t}`")),
        })
    }

    pub fn field_name(&self, t: Ty<'tcx>, variant: Option<VariantIdx>, field: FieldIdx) -> String {
        if let ty::Adt(def, _) = t.kind() {
            let variant = &def.variants()[variant.unwrap_or(VariantIdx::ZERO)];
            let name = variant.fields[field].name.as_str();
            if !name.starts_with(|c: char| c.is_ascii_digit()) {
                return name.to_string();
            }
        }
        format!("f{}", field.as_u32())
    }

    fn class_fields(&mut self, t: Ty<'tcx>, variant: Option<VariantIdx>) -> Result<Vec<(String, B)>> {
        let mut fields = Vec::new();
        for (i, field) in self.field_tys(t, variant)?.into_iter().enumerate() {
            if self.is_zst(field) {
                continue;
            }
            let name = self.field_name(t, variant, FieldIdx::from_usize(i));
            fields.push((name, self.ty(field)?));
        }
        Ok(fields)
    }

    pub fn struct_class(&mut self, t: Ty<'tcx>) -> Result<String> {
        let t = self.peel(t);
        let hint = match t.kind() {
            ty::Adt(def, _) => self.tcx.def_path_str(def.did()),
            ty::Closure(id, _) => format!("{}_closure", self.tcx.def_path_str(*id)),
            _ => "Tuple".into(),
        };
        let name = self.type_name(t, &hint);
        if !self.decls.contains_key(&name) {
            // Register first: recursive types refer to their own name.
            self.decls.insert(name.clone(), Item::Comment(String::new()));
            let fields = self.class_fields(t, None).inspect_err(|_| {
                self.decls.remove(&name);
            })?;
            self.decls.insert(name.clone(), Item::Class(name.clone(), fields));
        }
        Ok(name)
    }

    pub fn variant_class(&mut self, t: Ty<'tcx>, variant: VariantIdx) -> Result<String> {
        let ty::Adt(def, _) = t.kind() else {
            return self.error("variant of a non-enum");
        };
        let alias = self.enum_alias(t)?;
        let name = format!("{alias}__{}", def.variants()[variant].name);
        if !self.decls.contains_key(&name) {
            self.decls.insert(name.clone(), Item::Comment(String::new()));
            let fields = self.class_fields(t, Some(variant)).inspect_err(|_| {
                self.decls.remove(&name);
            })?;
            self.decls.insert(name.clone(), Item::Class(name.clone(), fields));
        }
        Ok(name)
    }

    pub fn enum_alias(&mut self, t: Ty<'tcx>) -> Result<String> {
        let ty::Adt(def, _) = t.kind() else {
            return self.error("enum alias of a non-enum");
        };
        let name = self.type_name(t, &self.tcx.def_path_str(def.did()));
        if !self.decls.contains_key(&name) {
            self.decls.insert(name.clone(), Item::Comment(String::new()));
            let mut members = Vec::new();
            for (index, _) in def.variants().iter_enumerated() {
                match self.variant_class(t, index) {
                    Ok(class) => members.push(B::Named(class)),
                    Err(e) => {
                        self.decls.remove(&name);
                        return Err(e);
                    }
                }
            }
            self.decls.insert(name.clone(), Item::Alias(name.clone(), B::Union(members)));
        }
        Ok(name)
    }

    /// Views and pointer objects are named by the BAML type they hold, so
    /// Rust types of one representation share them and casts between them
    /// keep the value.
    pub fn view_class(&mut self, element: Ty<'tcx>) -> Result<String> {
        let item = B::Array(Box::new(self.ty(element)?));
        Ok(self.view_class_of(item))
    }

    /// The view class over BAML array type `item`.
    pub fn view_class_of(&mut self, item: B) -> String {
        let name = format!("Slice__{}", crate::encode::digest(&item.to_string()));
        if !self.decls.contains_key(&name) {
            self.decls.insert(
                name.clone(),
                Item::Class(
                    name.clone(),
                    vec![
                        ("base".into(), item),
                        ("start".into(), B::Int),
                        ("len".into(), B::Int),
                    ],
                ),
            );
        }
        name
    }

    pub fn cell_class(&mut self, pointee: Ty<'tcx>) -> Result<String> {
        let value = self.ty(pointee)?;
        let name = format!("Ptr__{}", crate::encode::digest(&value.to_string()));
        if !self.decls.contains_key(&name) {
            self.decls.insert(
                name.clone(),
                Item::Class(
                    name.clone(),
                    vec![
                        ("get".into(), B::Function(vec![], Box::new(value.clone()))),
                        ("set".into(), B::Function(vec![value], Box::new(B::Void))),
                    ],
                ),
            );
        }
        Ok(name)
    }

    /// A value of type `t` used only to initialize a local before MIR's first
    /// assignment, which borrowck guarantees precedes every read.
    pub fn placeholder(&mut self, t: Ty<'tcx>, depth: usize) -> Result<E> {
        if depth > 32 {
            return self.error(format!("no finite placeholder for `{t}`"));
        }
        if self.is_zst(t) {
            return Ok(E::Null);
        }
        let t = self.peel(t);
        Ok(match t.kind() {
            ty::Bool => E::Bool(false),
            ty::Int(_) | ty::Uint(_) | ty::Char => E::Integer(0),
            ty::Float(_) => E::Float(0.0),
            ty::Array(..) => E::Array(vec![]),
            ty::Slice(element) => self.empty_view(*element)?,
            ty::Str => self.empty_view(self.tcx.types.u8)?,
            ty::FnPtr(..) => {
                let B::Function(params, result) = self.ty(t)? else {
                    unreachable!("fn pointers are functions")
                };
                let params = params
                    .into_iter()
                    .enumerate()
                    .map(|(i, p)| (format!("a{i}"), p))
                    .collect();
                E::Lambda(params, *result, vec![unreachable_stmt("uninitialized fn pointer")])
            }
            _ if let Some((pointee, mutable)) = self.pointee(t) => {
                match self.pointer(pointee, mutable) {
                    Pointer::Direct => self.placeholder(pointee, depth + 1)?,
                    Pointer::View(element) => self.empty_view(element)?,
                    Pointer::Cell => {
                        let class = self.cell_class(pointee)?;
                        let value = self.ty(pointee)?;
                        E::Construct(
                            class,
                            vec![
                                (
                                    "get".into(),
                                    E::Lambda(vec![], value.clone(), vec![unreachable_stmt("dangling pointer")]),
                                ),
                                (
                                    "set".into(),
                                    E::Lambda(
                                        vec![("v".into(), value)],
                                        B::Void,
                                        vec![unreachable_stmt("dangling pointer")],
                                    ),
                                ),
                            ],
                        )
                    }
                }
            }
            ty::Dynamic(..) => self.dyn_placeholder(t)?,
            _ if let Some(mapped) = self.mapped(t) => match mapped {
                Mapped::Array(_) => E::Array(vec![]),
                Mapped::Cursor(element) => self.empty_view(element)?,
                Mapped::Arguments => self.arguments(E::Array(vec![]), E::Integer(0), E::Integer(0), true, E::Array(vec![]))?,
                Mapped::Argument => self.argument_placeholder()?,
                Mapped::Once => self.once(E::Integer(super::sync::INCOMPLETE)),
                Mapped::Sorted(..) => E::Array(vec![]),
                Mapped::Entries(k, v) => self.entries_view(k, v, E::Array(vec![]), E::Integer(0), E::Integer(0))?,
                Mapped::Vacant(k, v) => {
                    let key = self.placeholder(k, depth + 1)?;
                    self.vacant(k, v, E::Array(vec![]), E::Integer(0), key)?
                }
                Mapped::Occupied(k, v) => self.occupied(k, v, E::Array(vec![]), E::Integer(0))?,
                Mapped::Table(t) => self.empty_table(t)?,
                Mapped::Bucket(t) => {
                    let table = self.empty_table(t)?;
                    self.bucket(t, table, E::Integer(0))?
                }
                Mapped::RawIter(t) => {
                    let table = self.empty_table(t)?;
                    self.raw_iter(t, table, E::Integer(0), E::Integer(0))?
                }
            },
            ty::Adt(def, _) if def.is_enum() => {
                // The first variant whose fields all have placeholders.
                for (index, _) in def.variants().iter_enumerated() {
                    if let Ok(value) = self.construct_placeholder(t, Some(index), depth) {
                        return Ok(value);
                    }
                }
                return self.error(format!("no placeholder for `{t}`"));
            }
            ty::Adt(..) | ty::Tuple(_) | ty::Closure(..) => self.construct_placeholder(t, None, depth)?,
            _ => return self.error(format!("no placeholder for `{t}`")),
        })
    }

    /// A union of several fields is a class of them all, of which the one
    /// last written holds its value: a read of another member, which
    /// reinterprets the bytes in Rust, sees a placeholder instead.
    pub fn union_value(&mut self, t: Ty<'tcx>, active: FieldIdx, value: Option<E>) -> Result<E> {
        let class = self.struct_class(t)?;
        let mut fields = Vec::new();
        for (i, field) in self.field_tys(t, None)?.into_iter().enumerate() {
            if self.is_zst(field) {
                continue;
            }
            let index = FieldIdx::from_usize(i);
            let v = match &value {
                Some(v) if index == active => v.clone(),
                _ => self.placeholder(field, 0)?,
            };
            fields.push((self.field_name(t, None, index), v));
        }
        Ok(E::Construct(class, fields))
    }

    pub fn empty_view(&mut self, element: Ty<'tcx>) -> Result<E> {
        self.view(element, E::Array(vec![]), E::Integer(0), E::Integer(0))
    }

    pub fn view(&mut self, element: Ty<'tcx>, base: E, start: E, len: E) -> Result<E> {
        let class = self.view_class(element)?;
        Ok(E::Construct(class, vec![("base".into(), base), ("start".into(), start), ("len".into(), len)]))
    }

    fn construct_placeholder(&mut self, t: Ty<'tcx>, variant: Option<VariantIdx>, depth: usize) -> Result<E> {
        let class = match variant {
            Some(v) => self.variant_class(t, v)?,
            None => self.struct_class(t)?,
        };
        let mut fields = Vec::new();
        for (i, field) in self.field_tys(t, variant)?.into_iter().enumerate() {
            if self.is_zst(field) {
                continue;
            }
            let name = self.field_name(t, variant, FieldIdx::from_usize(i));
            fields.push((name, self.placeholder(field, depth + 1)?));
        }
        Ok(E::Construct(class, fields))
    }
}

pub fn unreachable_stmt(message: &str) -> crate::baml_codegen::Stmt {
    crate::baml_codegen::Stmt::Eval(panic(message))
}

pub fn panic(message: &str) -> E {
    E::var("baml")
        .field("sys")
        .method("panic", vec![E::String(message.into())])
}
