//! Session-scoped interner of canonical [`RealizedTy<WireHead>`] -> pre-encoded
//! Borsh wire bytes indexed by `realized_type_id: u32`.
//!
//! Layout of `by_id`:
//! - `0..program.types.len()` aligns 1:1 with `baml_lib_describe.types[id]`:
//!   - Non-generic nominal classes, opaques, and `baml.host.Value` are
//!     pre-populated with `RealizedTy::Class(head, [])` and indexed in the
//!     immutable `by_non_generic_class` fast map (lock-free, allocation-free O(1)
//!     lookup during `REF_HANDLE` encoding).
//!   - Enums are pre-populated with `RealizedTy::Enum(head)`.
//!   - Non-generic interfaces are pre-populated with `RealizedTy::Interface(head, [], [])`.
//!   - Uninstantiated generic templates (`type_params > 0`) reserve their slot
//!     as `None` so all dynamically interned structural & generic types start at
//!     `id >= program.types.len()`.
//! - `program.types.len()..`: dynamically interned structural and generic
//!   `RealizedTy<WireHead>` values (`Box<int>`, `int[]`, `map<string, Team?>`,
//!   `(string, int)`, `(int) -> int throws never`, `Future<Team, never>`, etc.).

use std::{
    collections::HashMap,
    sync::{Arc, RwLock},
};

use baml_type::{
    RealizedTy,
    realized_wire::{WireHead, canonicalize, encode_realized_ty},
};
use bex2_abi::OSWorker;
use bex2_heap_types::Value;

use crate::program::{Program, RuntimeType, TypeKind};

struct InternedRealizedTy {
    #[allow(dead_code)]
    ty: RealizedTy<WireHead>,
    wire_bytes: Arc<[u8]>,
}

struct InternerInner {
    by_id: Vec<Option<InternedRealizedTy>>,
    by_ty: HashMap<RealizedTy<WireHead>, u32>,
}

/// Session-scoped interner mapping canonical [`RealizedTy<WireHead>`] values to
/// stable `u32` `realized_type_id`s and pre-encoded Borsh wire bytes.
pub struct RealizedTypeInterner {
    /// Immutable after init: non-generic `ClassObject` address -> `describe_type_id`.
    by_non_generic_class: HashMap<usize, u32>,
    inner: RwLock<InternerInner>,
}

impl RealizedTypeInterner {
    /// Pre-populates `0..program.types.len()` from `program` so nominal
    /// non-generic class/opaque/enum IDs match `baml_lib_describe.types[id]`.
    pub fn from_program(program: &Program) -> Self {
        let nominal_count = program.types.len();
        let mut by_id = Vec::with_capacity(nominal_count);
        let mut by_ty = HashMap::with_capacity(nominal_count);
        let mut by_non_generic_class = HashMap::new();

        for (idx, def) in program.types.iter().enumerate() {
            let id = idx as u32;
            let entry = match (&def.kind, def.runtime) {
                (
                    TypeKind::Class { .. } | TypeKind::Opaque | TypeKind::HostValue,
                    RuntimeType::Class(cls),
                ) if def.type_params == 0 => {
                    let type_tag = unsafe { cls.as_ref().type_tag().raw() };
                    let head = WireHead::new(type_tag, Some(id), def.qualified_name.clone());
                    let ty = RealizedTy::Class(head, Box::new([]));
                    let wire_bytes: Arc<[u8]> = encode_realized_ty(&ty).into();
                    by_non_generic_class.insert(cls.addr().as_ptr() as usize, id);
                    by_ty.insert(ty.clone(), id);
                    Some(InternedRealizedTy { ty, wire_bytes })
                }
                (TypeKind::Enum { .. }, RuntimeType::Enum(en)) => {
                    let type_tag = unsafe { en.as_ref().type_tag().raw() };
                    let head = WireHead::new(type_tag, Some(id), def.qualified_name.clone());
                    let ty = RealizedTy::Enum(head);
                    let wire_bytes: Arc<[u8]> = encode_realized_ty(&ty).into();
                    by_ty.insert(ty.clone(), id);
                    Some(InternedRealizedTy { ty, wire_bytes })
                }
                (TypeKind::Interface { .. }, RuntimeType::Interface(iface))
                    if def.type_params == 0 =>
                {
                    let type_tag = unsafe { iface.as_ref().type_tag().raw() };
                    let head = WireHead::new(type_tag, Some(id), def.qualified_name.clone());
                    let ty = RealizedTy::Interface(head, Box::new([]), Box::new([]));
                    let wire_bytes: Arc<[u8]> = encode_realized_ty(&ty).into();
                    by_ty.insert(ty.clone(), id);
                    Some(InternedRealizedTy { ty, wire_bytes })
                }
                _ => None,
            };
            by_id.push(entry);
        }

        Self {
            by_non_generic_class,
            inner: RwLock::new(InternerInner { by_id, by_ty }),
        }
    }

    /// Interns a canonical [`RealizedTy<WireHead>`], returning its session-stable
    /// `realized_type_id`.
    pub fn intern(&self, ty: &RealizedTy<WireHead>) -> u32 {
        let canonical = canonicalize(ty);
        {
            let guard = self
                .inner
                .read()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(&id) = guard.by_ty.get(&canonical) {
                return id;
            }
        }
        let mut guard = self
            .inner
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(&id) = guard.by_ty.get(&canonical) {
            return id;
        }
        let id = u32::try_from(guard.by_id.len()).expect("realized_type_id space fits u32");
        let wire_bytes: Arc<[u8]> = encode_realized_ty(&canonical).into();
        guard.by_id.push(Some(InternedRealizedTy {
            ty: canonical.clone(),
            wire_bytes,
        }));
        guard.by_ty.insert(canonical, id);
        id
    }

    /// Interns a canonical [`RealizedTy<WireHead>`], returning both its
    /// `realized_type_id` and its pre-encoded Borsh wire bytes.
    pub fn intern_and_bytes(&self, ty: &RealizedTy<WireHead>) -> (u32, Arc<[u8]>) {
        let canonical = canonicalize(ty);
        {
            let guard = self
                .inner
                .read()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(&id) = guard.by_ty.get(&canonical)
                && let Some(entry) = guard.by_id.get(id as usize).and_then(Option::as_ref)
            {
                return (id, Arc::clone(&entry.wire_bytes));
            }
        }
        let mut guard = self
            .inner
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(&id) = guard.by_ty.get(&canonical)
            && let Some(entry) = guard.by_id.get(id as usize).and_then(Option::as_ref)
        {
            return (id, Arc::clone(&entry.wire_bytes));
        }
        let id = u32::try_from(guard.by_id.len()).expect("realized_type_id space fits u32");
        let wire_bytes: Arc<[u8]> = encode_realized_ty(&canonical).into();
        guard.by_id.push(Some(InternedRealizedTy {
            ty: canonical.clone(),
            wire_bytes: Arc::clone(&wire_bytes),
        }));
        guard.by_ty.insert(canonical, id);
        (id, wire_bytes)
    }

    /// Interns the concrete runtime type of live heap `val` on `worker`.
    ///
    /// Fast path: non-generic `InstanceObject` / `RustInstanceObject` hits the
    /// immutable `by_non_generic_class` map with zero locks and zero allocations.
    pub fn intern_value(
        &self,
        worker: &OSWorker,
        program: &Program,
        val: Value,
    ) -> Result<u32, String> {
        if let Some(cls) = crate::encode::class_of(val)
            && let Some(&id) = self
                .by_non_generic_class
                .get(&(cls.addr().as_ptr() as usize))
        {
            return Ok(id);
        }
        let realized = bex2_runtime::reflect::value_concrete_ty(worker, val)
            .ok_or_else(|| "value has no concrete runtime type".to_string())?;
        let wired = realized.map_heads(&mut |head| program.wire_head(head));
        Ok(self.intern(&wired))
    }

    /// Interns the concrete runtime type of live heap `val` and returns both its
    /// `realized_type_id` and its pre-encoded Borsh wire bytes.
    pub fn intern_value_and_bytes(
        &self,
        worker: &OSWorker,
        program: &Program,
        val: Value,
    ) -> Result<(u32, Arc<[u8]>), String> {
        if let Some(cls) = crate::encode::class_of(val)
            && let Some(&id) = self
                .by_non_generic_class
                .get(&(cls.addr().as_ptr() as usize))
            && let Some(bytes) = self.get_bytes(id)
        {
            return Ok((id, bytes));
        }
        let realized = bex2_runtime::reflect::value_concrete_ty(worker, val)
            .ok_or_else(|| "value has no concrete runtime type".to_string())?;
        let wired = realized.map_heads(&mut |head| program.wire_head(head));
        Ok(self.intern_and_bytes(&wired))
    }

    /// Lock-only lookup of pre-encoded Borsh wire bytes by `realized_type_id`.
    /// Returns `None` for out-of-range IDs or unpopulated generic-template slots.
    pub fn get_bytes(&self, realized_type_id: u32) -> Option<Arc<[u8]>> {
        let guard = self
            .inner
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard
            .by_id
            .get(realized_type_id as usize)?
            .as_ref()
            .map(|entry| Arc::clone(&entry.wire_bytes))
    }
}

#[cfg(test)]
mod tests {
    use baml_type::{
        Freshness, Literal, Name, RealizedTy,
        realized_wire::{WireHead, decode_realized_ty},
    };

    use super::*;

    fn empty_interner(reserved_slots: usize) -> RealizedTypeInterner {
        RealizedTypeInterner {
            by_non_generic_class: HashMap::new(),
            inner: RwLock::new(InternerInner {
                by_id: (0..reserved_slots).map(|_| None).collect(),
                by_ty: HashMap::new(),
            }),
        }
    }

    #[test]
    fn dynamic_ids_start_after_reserved_nominal_slots_and_dedup() {
        let interner = empty_interner(5);
        assert!(interner.get_bytes(0).is_none());
        assert!(interner.get_bytes(4).is_none());
        assert!(interner.get_bytes(5).is_none());

        let list_int = RealizedTy::List(Box::new(RealizedTy::Int));
        let list_str = RealizedTy::List(Box::new(RealizedTy::String));

        let (id1, bytes1) = interner.intern_and_bytes(&list_int);
        assert_eq!(id1, 5);
        assert_eq!(decode_realized_ty(&bytes1).unwrap(), list_int);
        assert_eq!(interner.get_bytes(id1).as_deref(), Some(&*bytes1));

        // Dedup returns identical id and bytes.
        assert_eq!(interner.intern(&list_int), id1);

        let (id2, bytes2) = interner.intern_and_bytes(&list_str);
        assert_eq!(id2, 6);
        assert_ne!(id1, id2);
        assert_eq!(decode_realized_ty(&bytes2).unwrap(), list_str);
    }

    #[test]
    fn interner_canonicalizes_freshness_and_interface_assoc_order() {
        let interner = empty_interner(0);
        let fresh_lit = RealizedTy::Literal(Literal::Int(7), Freshness::Fresh);
        let reg_lit = RealizedTy::Literal(Literal::Int(7), Freshness::Regular);
        let id_a = interner.intern(&fresh_lit);
        let id_b = interner.intern(&reg_lit);
        assert_eq!(id_a, id_b);
        assert_eq!(
            decode_realized_ty(&interner.get_bytes(id_a).unwrap()).unwrap(),
            reg_lit
        );

        let head = WireHead::new(42, Some(1), "I");
        let iface1 = RealizedTy::Interface(
            head.clone(),
            Box::new([]),
            Box::new([
                (Name::new("B"), RealizedTy::Int),
                (Name::new("A"), RealizedTy::String),
            ]),
        );
        let iface2 = RealizedTy::Interface(
            head,
            Box::new([]),
            Box::new([
                (Name::new("A"), RealizedTy::String),
                (Name::new("B"), RealizedTy::Int),
            ]),
        );
        assert_eq!(interner.intern(&iface1), interner.intern(&iface2));
    }
}
