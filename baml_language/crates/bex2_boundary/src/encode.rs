//! BAML values → bytes (library to host).
//!
//! **Seam (frozen for phase 1).** Track C owns this file. The library calls
//! only [`Encoder::result`], [`Encoder::thrown`], [`Encoder::host_args`] and
//! [`classify_thrown`]. Encoding never allocates on the BAML heap and never
//! parks, so values read here stay where they are for the whole encode.
//!
//! Reads go through `baml_native_rt::__glue` and read-only object layouts of
//! `bex2_heap_types` (an instance's class, a value's layout).
//!
//! Skeleton coverage: null, bool, int, float, string, bytes, classes,
//! enums, lists, maps, tuples, optionals, unions (member index by the
//! value's run-time kind or class), the self-describing form of scalars,
//! listed and unlisted instances, and runtime panic strings.

use baml_native_rt::__glue as glue;
use bex2_abi::value_layout;
use bex2_heap_types::{ClassObject, InstanceObject, ObjectLayout, ThinPtr, Value};

use crate::{
    format::{MAX_DEPTH, Writer, dyn_tag},
    handles::HandleTable,
    program::{Lit, Program, RuntimeType, Ty},
};

/// Status a thrown value ends a call with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThrownKind {
    Threw,
    Panicked,
    /// `baml.panics.Exit { code }` / `baml.sys.exit(code)`.
    Exited(i64),
}

/// How a thrown value ends the call (README, "Results").
pub fn classify_thrown(value: Value) -> ThrownKind {
    if value.is_panic() {
        ThrownKind::Panicked
    } else {
        // TODO(track C): panic-class instances (ClassKind::PANIC), Exit.
        ThrownKind::Threw
    }
}

pub struct Encoder<'a> {
    pub program: &'a Program,
    pub handles: &'a HandleTable,
}

impl Encoder<'_> {
    /// The result of an export, in the typed form of its return type.
    pub fn result(&self, ty: &Ty, value: Value, out: &mut Vec<u8>) -> Result<(), String> {
        self.typed(ty, value, out, 0)
    }

    /// A thrown or panic value, self-describing (in the member form when
    /// `throws` is a union of two or more flat members).
    pub fn thrown(&self, throws: &Ty, value: Value, out: &mut Vec<u8>) -> Result<(), String> {
        if value.is_panic()
            && let Some(s) = Self::str_of(value)
        {
            // Runtime panics are message strings; the runtime ones the README
            // names cross as tag 13 instances of their class.
            let msg = s.strip_prefix("panic: ").unwrap_or(s);
            if msg.starts_with("DivisionByZero") {
                out.put_u8(dyn_tag::UNLISTED_INSTANCE);
                out.put_blob(b"baml.panics.DivisionByZero")?;
                out.put_count(0)?;
                return Ok(());
            }
            out.put_u8(dyn_tag::STRING);
            return out.put_blob(msg.as_bytes());
        }
        if let Ty::Union(members) = throws
            && let Some(i) = self.member_of(members, value)
        {
            out.put_u8(dyn_tag::MEMBER);
            out.put_u32(i as u32);
            return self.typed(&members[i], value, out, 1);
        }
        self.dynamic(value, out, 0)
    }

    /// The arguments of a host call: a `u32` count, then each value
    /// self-describing (member form under a union parameter type).
    pub fn host_args(
        &self,
        params: &[Ty],
        args: &[Value],
        out: &mut Vec<u8>,
    ) -> Result<(), String> {
        out.put_count(args.len())?;
        for (i, v) in args.iter().enumerate() {
            match params.get(i) {
                Some(Ty::Union(members)) if let Some(m) = self.member_of(members, *v) => {
                    out.put_u8(dyn_tag::MEMBER);
                    out.put_u32(m as u32);
                    self.typed(&members[m], *v, out, 1)?;
                }
                _ => self.dynamic(*v, out, 0)?,
            }
        }
        Ok(())
    }

    fn str_of(v: Value) -> Option<&'static str> {
        match unsafe { value_layout(v) } {
            Some(ObjectLayout::String | ObjectLayout::SmolString | ObjectLayout::StringSlice) => {
                Some(glue::borrow_str(v))
            }
            _ => None,
        }
    }

    fn typed(&self, ty: &Ty, v: Value, out: &mut Vec<u8>, depth: usize) -> Result<(), String> {
        if depth > MAX_DEPTH {
            return Err("value nested deeper than 256 levels".to_string());
        }
        match ty {
            Ty::Null | Ty::Literal(Lit::Int(_) | Lit::Bool(_) | Lit::String(_) | Lit::Float(_)) => {
            }
            Ty::Bool => out.put_u8(u8::from(v.as_boolean().ok_or("expected a bool")?)),
            Ty::Int => out.put_u64(v.as_int().ok_or("expected an int")? as u64),
            Ty::Float => out.put_u64(v.as_float().ok_or("expected a float")?.to_bits()),
            Ty::String => out.put_blob(Self::str_of(v).ok_or("expected a string")?.as_bytes())?,
            Ty::Bytes => out.put_blob(glue::borrow_bytes(v))?,
            Ty::Class(id) => {
                for (i, f) in self.program.fields(*id).iter().enumerate() {
                    self.typed(&f.ty, glue::instance_get_field(v, i), out, depth + 1)?;
                }
            }
            Ty::Enum(_) => out.put_u32(glue::enum_discriminant(v) as u32),
            Ty::List(elem) => {
                let n = glue::array_len(v);
                out.put_count(n)?;
                for i in 0..n {
                    let e = glue::array_get(v, i).unwrap_or(Value::NULL);
                    self.typed(elem, e, out, depth + 1)?;
                }
            }
            Ty::Map(kt, vt) => {
                let n = glue::map_len(v);
                out.put_count(n)?;
                for i in 0..n {
                    let (k, val) = glue::map_entry(v, i).ok_or("map changed while copied")?;
                    self.typed(kt, k, out, depth + 1)?;
                    self.typed(vt, val, out, depth + 1)?;
                }
            }
            Ty::Tuple(items) => {
                for (i, t) in items.iter().enumerate() {
                    self.typed(t, glue::tuple_get(v, i), out, depth + 1)?;
                }
            }
            Ty::Optional(inner) => {
                if v.is_null() {
                    out.put_u8(0);
                } else {
                    out.put_u8(1);
                    self.typed(inner, v, out, depth + 1)?;
                }
            }
            Ty::Union(members) => {
                let i = self
                    .member_of(members, v)
                    .ok_or("no union member takes the value")?;
                out.put_u32(i as u32);
                self.typed(&members[i], v, out, depth + 1)?;
            }
            Ty::Unknown | Ty::Erased => self.dynamic(v, out, depth)?,
            other => return Err(format!("type {other:?} is not in the phase 0 skeleton")),
        }
        Ok(())
    }

    /// The flat member that is exactly the value's run-time type.
    fn member_of(&self, members: &[Ty], v: Value) -> Option<usize> {
        let class = instance_class(v);
        // SAFETY: reads the value's header only.
        let layout = unsafe { value_layout(v) };
        members.iter().position(|m| match m {
            Ty::Int => v.as_int().is_some(),
            Ty::Float => v.as_float().is_some(),
            Ty::Bool => v.as_boolean().is_some(),
            Ty::String => Self::str_of(v).is_some(),
            Ty::Bytes => layout == Some(ObjectLayout::Bytes),
            Ty::List(_) => layout == Some(ObjectLayout::Array),
            Ty::Map(..) => layout == Some(ObjectLayout::Map),
            Ty::Class(id) => match (class, self.program.type_def(*id).runtime) {
                (Some(c), RuntimeType::Class(want)) => c == want,
                _ => false,
            },
            Ty::Enum(_) => layout == Some(ObjectLayout::EnumVariant),
            _ => false,
        })
    }

    /// The self-describing form.
    fn dynamic(&self, v: Value, out: &mut Vec<u8>, depth: usize) -> Result<(), String> {
        if depth > MAX_DEPTH {
            return Err("value nested deeper than 256 levels".to_string());
        }
        if v.is_null() {
            out.put_u8(dyn_tag::NULL);
        } else if let Some(b) = v.as_boolean() {
            out.put_u8(dyn_tag::BOOL);
            out.put_u8(u8::from(b));
        } else if let Some(i) = v.as_int() {
            out.put_u8(dyn_tag::INT);
            out.put_u64(i as u64);
        } else if let Some(f) = v.as_float() {
            out.put_u8(dyn_tag::FLOAT);
            out.put_u64(f.to_bits());
        } else if let Some(s) = Self::str_of(v) {
            out.put_u8(dyn_tag::STRING);
            out.put_blob(s.as_bytes())?;
        } else if let Some(class) = instance_class(v) {
            match self.program.class_id(class) {
                Some(id)
                    if matches!(
                        self.program.type_def(id).kind,
                        crate::program::TypeKind::Class { .. }
                    ) =>
                {
                    out.put_u8(dyn_tag::INSTANCE);
                    out.put_u32(id);
                    self.typed(&Ty::Class(id), v, out, depth + 1)?;
                }
                _ => {
                    let c = unsafe { class.as_ref() };
                    out.put_u8(dyn_tag::UNLISTED_INSTANCE);
                    out.put_blob(c.name().as_bytes())?;
                    let fields = c.fields();
                    out.put_count(fields.len())?;
                    for (i, f) in fields.iter().enumerate() {
                        out.put_blob(f.name.as_bytes())?;
                        self.dynamic(glue::instance_get_field(v, i), out, depth + 1)?;
                    }
                }
            }
        } else {
            return Err("value kind is not in the phase 0 skeleton".to_string());
        }
        Ok(())
    }
}

/// The class of an instance value, if it is one.
pub fn instance_class(v: Value) -> Option<ThinPtr<ClassObject>> {
    if unsafe { value_layout(v) } != Some(ObjectLayout::Instance) {
        return None;
    }
    let obj = v.as_ptr()?;
    // SAFETY: an instance's header and class pointer are immutable.
    Some(*unsafe { obj.cast::<InstanceObject>().as_ref() }.class())
}
