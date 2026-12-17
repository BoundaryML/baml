//! MIR constants to BAML values. rustc has already evaluated them; aggregates
//! are destructured with the interpreter's own field reads.

use super::repr::{Mapped, Pointer};
use super::{Ctx, Result};
use crate::baml_codegen::{Expr as E, Item, Ty as B};
use rustc_abi::{FieldIdx, VariantIdx};
use rustc_middle::mir::{
    self, ConstValue,
    interpret::{AllocId, ConstAllocation, GlobalAlloc, Scalar, alloc_range},
};
use rustc_middle::ty::{self, Ty};
use rustc_span::def_id::DefId;

impl<'tcx> Ctx<'tcx> {
    pub fn constant(&mut self, c: &mir::ConstOperand<'tcx>) -> Result<E> {
        let t = c.ty();
        if self.is_zst(t) {
            return Ok(E::Null);
        }
        let value = c
            .const_
            .eval(self.tcx, self.env, c.span)
            .map_err(|_| format!("constant `{c:?}` does not evaluate"))?;
        self.const_value(value, t)
    }

    pub fn const_value(&mut self, value: ConstValue, t: Ty<'tcx>) -> Result<E> {
        if self.is_zst(t) {
            return Ok(E::Null);
        }
        // A pattern type has its base type's representation.
        if let ty::Pat(base, _) = t.kind() {
            return self.const_value(value, *base);
        }
        match t.kind() {
            ty::Bool | ty::Int(_) | ty::Uint(_) | ty::Char | ty::Float(_) => {
                // Uninitialized bytes (a `MaybeUninit` not yet written) are
                // never read as this value: any value stands in.
                if self.uninit(value, t) {
                    return self.placeholder(t, 0);
                }
                let Some(Scalar::Int(int)) = self.scalar(value, t, false) else {
                    return self.error(format!("non-integer scalar constant of `{t}`"));
                };
                let bits = int.to_bits_unchecked();
                Ok(match t.kind() {
                    ty::Bool => E::Bool(bits != 0),
                    ty::Float(ty::FloatTy::F64) => E::Float(f64::from_bits(bits as u64)),
                    ty::Float(ty::FloatTy::F32) => E::Float(f32::from_bits(bits as u32) as f64),
                    ty::Float(_) => return self.error(format!("constant of `{t}`")),
                    _ => int_literal(self.int_bits(t, bits)),
                })
            }
            _ if let Some((pointee, mutable)) = self.pointee(t)
                && let Some(id) = self.static_target(value, t, pointee) =>
            {
                self.static_reference(id, pointee, mutable)
            }
            _ if let Some((pointee, mutable)) = self.pointee(t) => match self.pointer(pointee, mutable) {
                Pointer::View(element) => {
                    let Some((alloc_id, offset, len)) = self.slice_parts(value) else {
                        return self.error(format!("slice constant of `{t}`"));
                    };
                    let items = if matches!(element.kind(), ty::Uint(ty::UintTy::U8)) {
                        let target = self.allocation(alloc_id).ok_or("slice constant outside memory")?;
                        let range = alloc_range(offset, rustc_abi::Size::from_bytes(len));
                        let bytes = target
                            .inner()
                            .get_bytes_strip_provenance(&self.tcx, range)
                            .map_err(|_| format!("bytes of slice constant of `{t}`"))?;
                        bytes.iter().map(|b| E::Integer(u128::from(*b))).collect()
                    } else {
                        let size = self
                            .tcx
                            .layout_of(self.env.as_query_input(element))
                            .map_err(|_| format!("no layout for `{element}`"))?
                            .size;
                        let mut items = Vec::new();
                        for i in 0..len {
                            let at = ConstValue::Indirect { alloc_id, offset: offset + size * i };
                            items.push(self.const_value(at, element)?);
                        }
                        items
                    };
                    let len = E::Integer(u128::from(len));
                    self.view(element, E::Array(items), E::Integer(0), len)
                }
                Pointer::Direct => match self.deref_const(value, t) {
                    Some(pointee_value) => self.const_value(pointee_value, pointee),
                    None => self.error(format!("reference constant of `{t}`")),
                },
                Pointer::Cell => self.error(format!("mutable reference constant of `{t}`")),
            },
            _ if self.is_arguments(t) => self.arguments_const(value, t),
            // Constant evaluation cannot allocate, so a constant `Vec` is
            // empty.
            _ if matches!(self.mapped(t), Some(Mapped::Array(_) | Mapped::Sorted(..))) => Ok(E::Array(vec![])),
            _ if matches!(self.mapped(t), Some(Mapped::Once)) => self.once_const(value, t),
            // An empty table, as a constant one is.
            _ if let Some(Mapped::Table(element)) = self.mapped(t) => self.empty_table(element),
            _ if let Some(data) = self.encoded(t) => self.io_repr_const(value, t, data),
            ty::FnPtr(..) => self.fn_pointer_const(value, t),
            ty::Adt(def, _) if def.is_union() || self.transparent(t).is_some() => self.union_const(value, t),
            &ty::Array(element, len) if let ConstValue::Indirect { alloc_id, offset } = value => {
                // Elements in memory, read one at a time: rustc only
                // destructures small arrays.
                let len = len.try_to_target_usize(self.tcx).ok_or("array constant of unknown length")?;
                let size = self
                    .tcx
                    .layout_of(self.env.as_query_input(element))
                    .map_err(|_| format!("no layout for `{element}`"))?
                    .size;
                let mut items = Vec::new();
                for i in 0..len {
                    let at = ConstValue::Indirect { alloc_id, offset: offset + size * i };
                    items.push(self.const_value(at, element)?);
                }
                Ok(E::Array(items))
            }
            ty::Adt(..) | ty::Tuple(_) | ty::Array(..) => {
                let Some(parts) = self.tcx.try_destructure_mir_constant_for_user_output(value, t) else {
                    if let ConstValue::Indirect { alloc_id, offset } = value
                        && !matches!(t.kind(), ty::Array(..))
                    {
                        return self.aggregate_in_memory(alloc_id, offset, t);
                    }
                    return self.error(format!("aggregate constant of `{t}` does not destructure"));
                };
                if let ty::Array(..) = t.kind() {
                    let mut items = Vec::new();
                    for &(field, field_ty) in parts.fields {
                        items.push(self.const_value(field, field_ty)?);
                    }
                    return Ok(E::Array(items));
                }
                let class = match (t.kind(), parts.variant) {
                    (ty::Adt(def, _), Some(variant)) if def.is_enum() => self.variant_class(t, variant)?,
                    _ => self.struct_class(t)?,
                };
                let mut fields = Vec::new();
                for (i, &(field, field_ty)) in parts.fields.iter().enumerate() {
                    if self.is_zst(field_ty) {
                        continue;
                    }
                    let name = self.field_name(t, parts.variant, FieldIdx::from_usize(i));
                    fields.push((name, self.const_value(field, field_ty)?));
                }
                Ok(E::Construct(class, fields))
            }
            _ => self.error(format!("constant of `{t}`")),
        }
    }

    /// The `static` a pointer constant points to, when it points to the
    /// whole of one.
    fn static_target(&self, value: ConstValue, t: Ty<'tcx>, pointee: Ty<'tcx>) -> Option<DefId> {
        let Scalar::Ptr(pointer, _) = self.scalar(value, t, true)? else {
            return None;
        };
        let (provenance, offset) = pointer.prov_and_relative_offset();
        let id = provenance.alloc_id();
        let GlobalAlloc::Static(def) = self.tcx.global_alloc(id) else {
            return None;
        };
        let static_ty = self.tcx.type_of(def).instantiate_identity().skip_normalization();
        (offset.bytes() == 0 && static_ty == pointee).then_some(def)
    }

    /// A pointer to a `static`: the static is a top-level binding holding
    /// its value, or a one-element array of it when pointers to it are
    /// get/set objects, so every use shares one value. A thread-local is a
    /// static too: BAML code here runs on one thread.
    pub fn static_reference(&mut self, def: DefId, pointee: Ty<'tcx>, mutable: bool) -> Result<E> {
        let name = format!(
            "static__{}__{}",
            super::sanitize(&self.tcx.def_path_str(def)),
            crate::encode::digest(&self.path_key(def))
        );
        let boxed = matches!(self.pointer(pointee, mutable), Pointer::Cell);
        if !self.decls.contains_key(&name) {
            // Register first: an initializer can point to its own static.
            self.decls.insert(name.clone(), Item::Comment(String::new()));
            let declared = (|| {
                let alloc = self.tcx.eval_static_initializer(def).map_err(|_| format!("static `{name}` does not evaluate"))?;
                let memory = self.tcx.reserve_and_set_memory_alloc(alloc);
                let initial = self.const_value(ConstValue::Indirect { alloc_id: memory, offset: rustc_abi::Size::ZERO }, pointee)?;
                let ty = self.ty(pointee)?;
                Ok(if boxed {
                    Item::Const(name.clone(), B::Array(Box::new(ty)), E::Array(vec![initial]))
                } else {
                    Item::Const(name.clone(), ty, initial)
                })
            })();
            match declared {
                Ok(item) => {
                    self.decls.insert(name.clone(), item);
                }
                Err(e) => {
                    self.decls.remove(&name);
                    return Err(e);
                }
            }
        }
        if boxed {
            self.reference(E::var(name).index(E::Integer(0)), pointee, mutable, false)
        } else {
            Ok(E::var(name))
        }
    }

    /// A function pointer constant: a function value calling its target.
    fn fn_pointer_const(&mut self, value: ConstValue, t: Ty<'tcx>) -> Result<E> {
        let Some(Scalar::Ptr(pointer, _)) = self.scalar(value, t, true) else {
            return self.error(format!("constant of `{t}`"));
        };
        let (provenance, _) = pointer.prov_and_relative_offset();
        let GlobalAlloc::Function { instance } = self.tcx.global_alloc(provenance.alloc_id()) else {
            return self.error(format!("constant of `{t}` that is not a function"));
        };
        self.fn_value(instance, t)
    }

    /// A union constant. Which member is active is not recorded, so each
    /// member is read from the bytes, and one the bytes do not make (an
    /// inactive member) is a placeholder.
    fn union_const(&mut self, value: ConstValue, t: Ty<'tcx>) -> Result<E> {
        let ConstValue::Indirect { .. } = value else {
            return self.error(format!("union constant of `{t}`"));
        };
        if let Some(inner) = self.transparent(t) {
            return self.const_value(value, inner);
        }
        let class = self.struct_class(t)?;
        let mut fields = Vec::new();
        for (i, field) in self.field_tys(t, None)?.into_iter().enumerate() {
            if self.is_zst(field) {
                continue;
            }
            let member = match self.const_value(value, field) {
                Ok(member) => member,
                Err(_) => self.placeholder(field, 0)?,
            };
            fields.push((self.field_name(t, None, FieldIdx::from_usize(i)), member));
        }
        Ok(E::Construct(class, fields))
    }

    /// The scalar `value` holds, reading it from memory if it is stored there.
    pub fn scalar(&self, value: ConstValue, t: Ty<'tcx>, provenance: bool) -> Option<Scalar> {
        match value {
            ConstValue::Scalar(scalar) => Some(scalar),
            ConstValue::Indirect { alloc_id, offset } => {
                let size = self.tcx.layout_of(self.env.as_query_input(t)).ok()?.size;
                // Only a pointer-sized value can carry a pointer.
                if provenance && size != self.tcx.data_layout.pointer_size() {
                    return None;
                }
                let alloc = self.allocation(alloc_id)?;
                alloc.inner().read_scalar(&self.tcx, alloc_range(offset, size), provenance).ok()
            }
            _ => None,
        }
    }

    /// Struct, tuple or enum `t` at `offset` in allocation `alloc_id`, read
    /// field by field from its layout: rustc destructures only constants it
    /// can evaluate on its own, not one inside a `static`'s memory.
    fn aggregate_in_memory(&mut self, alloc_id: AllocId, offset: rustc_abi::Size, t: Ty<'tcx>) -> Result<E> {
        use rustc_abi::{TagEncoding, Variants};
        use rustc_middle::ty::layout::LayoutOf;
        let tcx = self.tcx;
        let cx = ty::layout::LayoutCx::new(tcx, self.env);
        let layout = cx.layout_of(t).map_err(|_| format!("no layout for `{t}`"))?;
        let alloc = self.allocation(alloc_id).ok_or_else(|| format!("constant of `{t}` in unreadable memory"))?;
        let variant = match (t.kind(), &layout.variants) {
            (ty::Adt(def, _), Variants::Single { index }) if def.is_enum() => Some(*index),
            (ty::Adt(def, _), Variants::Multiple { tag, tag_encoding, tag_field, .. }) => {
                let at = offset + layout.fields.offset(tag_field.as_usize());
                let bits = alloc
                    .inner()
                    .read_scalar(&tcx, alloc_range(at, tag.size(&tcx)), false)
                    .ok()
                    .and_then(|s| s.to_bits(tag.size(&tcx)).discard_err())
                    .ok_or_else(|| format!("unreadable tag of a `{t}` constant"))?;
                Some(match tag_encoding {
                    TagEncoding::Direct => def
                        .discriminants(tcx)
                        .find(|(_, d)| tag.size(&tcx).truncate(d.val) == bits)
                        .map(|(v, _)| v)
                        .ok_or_else(|| format!("no variant of `{t}` with tag {bits}"))?,
                    &TagEncoding::Niche { untagged_variant, niche_variants, niche_start } => {
                        let relative = tag.size(&tcx).truncate(bits.wrapping_sub(niche_start));
                        let span = u128::from(niche_variants.last.as_u32() - niche_variants.start.as_u32());
                        if relative <= span {
                            VariantIdx::from_u32(niche_variants.start.as_u32() + relative as u32)
                        } else {
                            untagged_variant
                        }
                    }
                })
            }
            _ => None,
        };
        let fields_layout = match variant {
            Some(v) => layout.for_variant(&cx, v),
            None => layout,
        };
        let class = match variant {
            Some(v) => self.variant_class(t, v)?,
            None => self.struct_class(t)?,
        };
        let mut fields = Vec::new();
        for (i, field_ty) in self.field_tys(t, variant)?.into_iter().enumerate() {
            if self.is_zst(field_ty) {
                continue;
            }
            let at = ConstValue::Indirect { alloc_id, offset: offset + fields_layout.fields.offset(i) };
            let name = self.field_name(t, variant, FieldIdx::from_usize(i));
            fields.push((name, self.const_value(at, field_ty)?));
        }
        Ok(E::Construct(class, fields))
    }

    fn uninit(&self, value: ConstValue, t: Ty<'tcx>) -> bool {
        let ConstValue::Indirect { alloc_id, offset } = value else {
            return false;
        };
        let (Ok(layout), Some(alloc)) = (self.tcx.layout_of(self.env.as_query_input(t)), self.allocation(alloc_id)) else {
            return false;
        };
        alloc.inner().init_mask().is_range_initialized(alloc_range(offset, layout.size)).is_err()
    }

    /// Where the elements of a slice pointer constant are, and how many.
    fn slice_parts(&self, value: ConstValue) -> Option<(AllocId, rustc_abi::Size, u64)> {
        Some(match value {
            ConstValue::Slice { alloc_id, meta } => (alloc_id, rustc_abi::Size::ZERO, meta),
            ConstValue::Indirect { alloc_id, offset } => {
                let holder = self.allocation(alloc_id)?;
                let pointer_size = self.tcx.data_layout.pointer_size();
                let data = holder.inner().read_scalar(&self.tcx, alloc_range(offset, pointer_size), true).ok()?;
                let len = holder
                    .inner()
                    .read_scalar(&self.tcx, alloc_range(offset + pointer_size, pointer_size), false)
                    .ok()?;
                let Scalar::Ptr(pointer, _) = data else {
                    return None;
                };
                let (provenance, start) = pointer.prov_and_relative_offset();
                let len = len.to_target_usize(&self.tcx).discard_err()?;
                (provenance.alloc_id(), start, len)
            }
            _ => return None,
        })
    }

    /// The bytes of a global allocation: constant memory, or the initializer
    /// of a `static` that never changes (immutable and without interior
    /// mutability), which a constant may then copy.
    pub fn allocation(&self, id: AllocId) -> Option<ConstAllocation<'tcx>> {
        match self.tcx.global_alloc(id) {
            GlobalAlloc::Memory(alloc) => Some(alloc),
            GlobalAlloc::Static(def) => {
                let t = self.tcx.type_of(def).instantiate_identity().skip_normalization();
                let frozen = self.tcx.static_mutability(def) == Some(rustc_middle::mir::Mutability::Not)
                    && t.is_freeze(self.tcx, self.env);
                frozen.then(|| self.tcx.eval_static_initializer(def).ok()).flatten()
            }
            _ => None,
        }
    }

    /// A constant `io::Error` `Repr` (`Ctx::encoded`), decoded as std's
    /// `decode_repr` does: the low two bits tag the variant, and an `Os` or
    /// `Simple` payload is in the high 32 bits. A constant cannot allocate,
    /// so it is never `Custom`.
    fn io_repr_const(&mut self, value: ConstValue, t: Ty<'tcx>, data: Ty<'tcx>) -> Result<E> {
        const TAG_MASK: u128 = 0b11;
        const TAG_SIMPLE_MESSAGE: u128 = 0b00;
        const TAG_OS: u128 = 0b10;
        const TAG_SIMPLE: u128 = 0b11;
        let ty::Adt(def, _) = data.kind() else {
            return self.error(format!("`{data}` is not an enum"));
        };
        let scalar = self.scalar(value, t, true).ok_or_else(|| format!("constant of `{t}` is not a pointer"))?;
        let (name, payload) = match scalar {
            Scalar::Ptr(pointer, _) if u128::from(pointer.prov_and_relative_offset().1.bytes()) & TAG_MASK == TAG_SIMPLE_MESSAGE => {
                ("SimpleMessage", ConstValue::Scalar(scalar))
            }
            Scalar::Int(int) if int.to_bits_unchecked() & TAG_MASK == TAG_OS => {
                let code = (int.to_bits_unchecked() as u64 as i64 >> 32) as i32;
                ("Os", ConstValue::Scalar(Scalar::from_i32(code)))
            }
            Scalar::Int(int) if int.to_bits_unchecked() & TAG_MASK == TAG_SIMPLE => {
                let kind = (int.to_bits_unchecked() >> 32) as u8;
                ("Simple", ConstValue::Scalar(Scalar::from_u8(kind)))
            }
            _ => return self.error(format!("constant of `{t}` with an unknown tag")),
        };
        let (variant, _) = def
            .variants()
            .iter_enumerated()
            .find(|(_, v)| v.name.as_str() == name)
            .ok_or_else(|| format!("`{data}` has no variant `{name}`"))?;
        let field_ty = self.field_tys(data, Some(variant))?[0];
        let field = self.field_name(data, Some(variant), FieldIdx::ZERO);
        let class = self.variant_class(data, variant)?;
        Ok(E::Construct(class, vec![(field, self.const_value(payload, field_ty)?)]))
    }

    /// The pointee of the thin pointer constant `value`, as a value in memory.
    fn deref_const(&self, value: ConstValue, t: Ty<'tcx>) -> Option<ConstValue> {
        let Scalar::Ptr(pointer, _) = self.scalar(value, t, true)? else {
            return None;
        };
        let (provenance, offset) = pointer.prov_and_relative_offset();
        Some(ConstValue::Indirect { alloc_id: provenance.alloc_id(), offset })
    }

    /// The value of `bits` as a 64-bit BAML int: sign-extended for signed
    /// types, the same bits for unsigned ones (u64 above `i64::MAX` wraps).
    pub fn int_bits(&self, t: Ty<'tcx>, bits: u128) -> i64 {
        let (width, signed) = self.int_width(t);
        if signed {
            let shift = 128 - width;
            ((bits << shift) as i128 >> shift) as i64
        } else {
            bits as u64 as i64
        }
    }

    /// Bit width and signedness of an integer, `char` or `bool` type.
    pub fn int_width(&self, t: Ty<'tcx>) -> (u32, bool) {
        let pointer = self.tcx.data_layout.pointer_size().bits() as u32;
        match t.kind() {
            ty::Int(i) => (i.bit_width().map_or(pointer, |w| w as u32), true),
            ty::Uint(u) => (u.bit_width().map_or(pointer, |w| w as u32), false),
            ty::Char => (32, false),
            ty::Bool => (8, false),
            _ => (64, true),
        }
    }
}

/// An `int` literal; BAML has no negative literals, and `i64::MIN` has no
/// positive counterpart.
pub fn int_literal(value: i64) -> E {
    if value >= 0 {
        E::Integer(value as u128)
    } else if value == i64::MIN {
        E::Integer(0)
            .binary("-", E::Integer(i64::MAX as u128))
            .binary("-", E::Integer(1))
    } else {
        E::Integer(0).binary("-", E::Integer(value.unsigned_abs() as u128))
    }
}
