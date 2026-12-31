//! Schema-independent read-only scanner over flat Format v7 wire buffers.
//!
//! Finds every handle id (to pin), host value token, and host function id
//! (to report dropped exactly once) without needing `Program`, `Ty`, recursion,
//! or a BAML worker.

use crate::{
    format::{Reader, slot_tag},
    hostfn::{REPLY_HOST_ERROR, REPLY_PANIC, REPLY_RETURNED, REPLY_THREW},
    program::{Program, Ty, TypeId, TypeKind},
};

/// What a walk found, in byte order. Ids after the point where the bytes
/// stopped parsing are not reported.
#[derive(Default, Debug)]
pub struct Found {
    pub handles: Vec<u64>,
    pub host_values: Vec<u64>,
    pub host_fns: Vec<u64>,
}

impl Found {
    pub fn is_empty(&self) -> bool {
        self.handles.is_empty() && self.host_values.is_empty() && self.host_fns.is_empty()
    }
}

/// Scans a flat slot sequence (`u32 count` + `count` flat slots), used for
/// export call arguments, callable arguments, and `REPLY_HOST_ERROR`.
pub fn slot_seq(bytes: &[u8]) -> Found {
    let mut r = Reader::new(bytes);
    let mut found = Found::default();
    if let Ok(n) = r.slot_count() {
        for _ in 0..n {
            if scan_slot(&mut r, &mut found).is_err() {
                break;
            }
        }
    }
    found
}

/// Scans a single flat slot.
pub fn single_slot(bytes: &[u8]) -> Found {
    let mut r = Reader::new(bytes);
    let mut found = Found::default();
    let _ = scan_slot(&mut r, &mut found);
    found
}

/// Scans a host reply buffer according to its reply `status`.
pub fn reply(status: u32, bytes: &[u8]) -> Found {
    match status {
        REPLY_RETURNED | REPLY_THREW | REPLY_PANIC => single_slot(bytes),
        REPLY_HOST_ERROR => slot_seq(bytes),
        _ => Found::default(),
    }
}

fn scan_slot(r: &mut Reader<'_>, found: &mut Found) -> Result<(), ()> {
    let tag = r.u8().map_err(|_| ())?;
    match tag {
        slot_tag::NULL | slot_tag::OMITTED => Ok(()),
        slot_tag::BOOL => r.take(1).map(|_| ()).map_err(|_| ()),
        slot_tag::INT | slot_tag::FLOAT | slot_tag::ENUM => r.take(8).map(|_| ()).map_err(|_| ()),
        slot_tag::STRING | slot_tag::BYTES | slot_tag::TYPE => r.blob().map(|_| ()).map_err(|_| ()),
        slot_tag::BIGINT => {
            r.take(1).map_err(|_| ())?;
            r.blob().map(|_| ()).map_err(|_| ())
        }
        slot_tag::UNLISTED_ENUM => {
            r.blob().map_err(|_| ())?;
            r.blob().map(|_| ()).map_err(|_| ())
        }
        slot_tag::HANDLE => {
            found.handles.push(r.u64().map_err(|_| ())?);
            Ok(())
        }
        slot_tag::REF_HANDLE => {
            found.handles.push(r.u64().map_err(|_| ())?);
            r.take(5).map(|_| ()).map_err(|_| ())
        }
        slot_tag::HOST_FUNCTION => {
            found.host_fns.push(r.u64().map_err(|_| ())?);
            Ok(())
        }
        slot_tag::HOST_VALUE => {
            found.host_values.push(r.u64().map_err(|_| ())?);
            Ok(())
        }
        slot_tag::PANIC_RECORD => {
            r.blob().map_err(|_| ())?;
            let n = r.slot_count().map_err(|_| ())?;
            for _ in 0..n {
                r.blob().map_err(|_| ())?;
                scan_leaf_slot(r)?;
            }
            Ok(())
        }
        _ => Err(()),
    }
}

/// Scans a leaf-only slot inside a `PANIC_RECORD` (never contains handles or nested records).
fn scan_leaf_slot(r: &mut Reader<'_>) -> Result<(), ()> {
    let tag = r.u8().map_err(|_| ())?;
    match tag {
        slot_tag::NULL => Ok(()),
        slot_tag::BOOL => r.take(1).map(|_| ()).map_err(|_| ()),
        slot_tag::INT | slot_tag::FLOAT | slot_tag::ENUM => r.take(8).map(|_| ()).map_err(|_| ()),
        slot_tag::STRING | slot_tag::BYTES | slot_tag::TYPE => r.blob().map(|_| ()).map_err(|_| ()),
        slot_tag::BIGINT => {
            r.take(1).map_err(|_| ())?;
            r.blob().map(|_| ()).map_err(|_| ())
        }
        slot_tag::UNLISTED_ENUM => {
            r.blob().map_err(|_| ())?;
            r.blob().map(|_| ()).map_err(|_| ())
        }
        _ => Err(()),
    }
}

/// The type id of `baml.errors.HostCallable`, if the program lists it.
pub fn host_callable(program: &Program) -> Option<TypeId> {
    program
        .types
        .iter()
        .position(|t| t.qualified_name == "baml.errors.HostCallable")
        .map(|i| i as TypeId)
}

/// Whether a listed type is `baml.host.Value`.
pub fn is_host_value_type(program: &Program, id: TypeId) -> bool {
    let t = program.type_def(id);
    matches!(t.kind, TypeKind::HostValue) || t.qualified_name == "baml.host.Value"
}

/// `ty` with every `TypeParam(i)` replaced by `args[i]`.
pub fn substitute(ty: &Ty, args: &[Ty]) -> Ty {
    if args.is_empty() {
        return ty.clone();
    }
    Program::substitute(ty, args)
}

/// The flat members of a declared type and whether null is in it.
pub fn flat_view(ty: &Ty) -> (&[Ty], bool) {
    match ty {
        Ty::Optional(inner) => match &**inner {
            Ty::Union(ms) => (ms.as_slice(), true),
            other => (std::slice::from_ref(other), true),
        },
        Ty::Union(ms) => (ms.as_slice(), false),
        Ty::Null => (&[], true),
        other => (std::slice::from_ref(other), false),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn substitution_normalises_like_the_type_model() {
        let opt = |t: Ty| Ty::Optional(Box::new(t));
        let t = opt(Ty::TypeParam(0));
        assert_eq!(substitute(&t, &[opt(Ty::Int)]), opt(Ty::Int));
        let u = Ty::Union(vec![Ty::TypeParam(0), Ty::Int]);
        assert_eq!(substitute(&u, &[Ty::Int]), Ty::Int);
        let l = Ty::List(Box::new(Ty::TypeParam(0)));
        let union = Ty::Union(vec![Ty::Int, Ty::String]);
        assert_eq!(
            substitute(&l, std::slice::from_ref(&union)),
            Ty::List(Box::new(union))
        );
        for ty in [t, u, l] {
            for arg in [opt(Ty::Int), Ty::Int, opt(opt(Ty::String))] {
                assert_eq!(
                    substitute(&ty, std::slice::from_ref(&arg)),
                    Program::substitute(&ty, &[arg])
                );
            }
        }
    }
}
