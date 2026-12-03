//! Read-only view of the program tables emitted by `baml_cranelift`
//! (`baml_export_table`), plus small helpers over `TypeObject`s and the
//! `describe` JSON.
//!
//! Function id = position in the export table's function list. Type id =
//! position in its type list. Both are stable for one build of a library.

use std::collections::HashMap;

use bex2_heap_types::{
    exports::{ExportTable, ExportedFunc, ExportedParam, ExportedType},
    object::{ClassObject, EnumVariantObject, FieldDesc, TypeKind, TypeObject},
};
use serde_json::{Value as Json, json};

/// Static tables of one compiled program.
pub struct Program {
    pub funcs: &'static [ExportedFunc],
    pub types: &'static [ExportedType],
    /// `ClassObject` address (class or enum) → type id.
    class_ids: HashMap<usize, u32>,
}

/// Returns `&[T]` for a `(ptr, len)` pair from a static table.
///
/// # Safety
/// `ptr` must point to `len` valid `T`s that live for the whole program.
unsafe fn static_slice<T>(ptr: *const T, len: usize) -> &'static [T] {
    if ptr.is_null() || len == 0 {
        &[]
    } else {
        // SAFETY: the caller guarantees `len` valid, immutable, 'static elements.
        unsafe { std::slice::from_raw_parts(ptr, len) }
    }
}

/// Reads a static UTF-8 string from a table (empty when null or invalid).
///
/// # Safety
/// `(ptr, len)` must describe static bytes.
pub unsafe fn static_str(ptr: *const u8, len: usize) -> &'static str {
    // SAFETY: forwarded caller contract.
    let bytes = unsafe { static_slice(ptr, len) };
    std::str::from_utf8(bytes).unwrap_or("")
}

impl Program {
    /// # Safety
    /// `table` must be a valid export table emitted by `baml_cranelift`, living
    /// for the rest of the process.
    pub unsafe fn new(table: &'static ExportTable) -> Self {
        // SAFETY: the export table's arrays are static `.rodata` emitted with these lengths.
        let funcs = unsafe { static_slice(table.funcs_ptr, table.func_count) };
        // SAFETY: as above.
        let types = unsafe { static_slice(table.types_ptr, table.type_count) };
        let mut class_ids = HashMap::new();
        for (i, t) in types.iter().enumerate() {
            if t.ty.is_null() {
                continue;
            }
            // SAFETY: `t.ty` is a static `TypeObject`.
            let class = unsafe { (*t.ty).class };
            if !class.is_null() {
                class_ids.insert(class as usize, u32::try_from(i).unwrap_or(u32::MAX));
            }
        }
        Self {
            funcs,
            types,
            class_ids,
        }
    }

    pub fn func(&self, id: u32) -> Option<&'static ExportedFunc> {
        self.funcs.get(id as usize)
    }

    pub fn params(f: &'static ExportedFunc) -> &'static [ExportedParam] {
        // SAFETY: the parameter array is static `.rodata` emitted with `param_count` entries.
        unsafe { static_slice(f.params_ptr, f.param_count) }
    }

    /// Type id of a listed class or enum.
    pub fn type_id_of(&self, class: *const ClassObject) -> Option<u32> {
        self.class_ids.get(&(class as usize)).copied()
    }

    /// Class (or enum) object of a listed type id.
    pub fn class_of(&self, id: u32) -> Option<*const ClassObject> {
        let t = self.types.get(id as usize)?;
        if t.ty.is_null() {
            return None;
        }
        // SAFETY: `t.ty` is a static `TypeObject`.
        let class = unsafe { (*t.ty).class };
        (!class.is_null()).then_some(class)
    }

    /// The `describe` document: every exported function and type, as JSON.
    pub fn describe(&self) -> Vec<u8> {
        let funcs: Vec<Json> = self
            .funcs
            .iter()
            .enumerate()
            .map(|(id, f)| {
                let params: Vec<Json> = Self::params(f)
                    .iter()
                    .map(|p| {
                        json!({
                            // SAFETY: parameter names are static strings.
                            "name": unsafe { static_str(p.name_ptr, p.name_len) },
                            "type": self.describe_type(p.ty, 0),
                            "has_default": p.has_default != 0,
                        })
                    })
                    .collect();
                json!({
                    "id": id,
                    // SAFETY: function names and docs are static strings.
                    "name": unsafe { static_str(f.name_ptr, f.name_len) },
                    "doc": unsafe { static_str(f.doc_ptr, f.doc_len) },
                    "params": params,
                    "returns": self.describe_type(f.return_ty, 0),
                })
            })
            .collect();
        let types: Vec<Json> = self
            .types
            .iter()
            .enumerate()
            .map(|(id, t)| self.describe_type_def(id, t))
            .collect();
        let doc = json!({
            "format": 1,
            "functions": funcs,
            "types": types,
        });
        serde_json::to_vec(&doc).unwrap_or_default()
    }

    fn describe_type_def(&self, id: usize, t: &ExportedType) -> Json {
        // SAFETY: type names are static strings.
        let name = unsafe { static_str(t.name_ptr, t.name_len) };
        if t.ty.is_null() {
            return json!({ "id": id, "name": name, "kind": "unknown" });
        }
        // SAFETY: `t.ty` is a static `TypeObject`.
        let ty = unsafe { &*t.ty };
        match ty.kind {
            TypeKind::Class if !ty.class.is_null() => {
                // SAFETY: `ty.class` is a static `ClassObject`.
                let class = unsafe { &*ty.class };
                if is_opaque_class(class) {
                    return json!({ "id": id, "name": name, "kind": "opaque" });
                }
                let fields: Vec<Json> = class_fields(class)
                    .iter()
                    .map(|fd| {
                        json!({
                            // SAFETY: field names are static strings.
                            "name": unsafe { static_str(fd.name_ptr, fd.name_len) },
                            "type": self.describe_type(fd.ty, 0),
                        })
                    })
                    .collect();
                json!({ "id": id, "name": name, "kind": "class", "fields": fields })
            }
            TypeKind::Enum if !ty.class.is_null() => {
                // SAFETY: `ty.class` is a static enum `ClassObject`.
                let variants: Vec<Json> = enum_variants(unsafe { &*ty.class })
                    .iter()
                    .map(|&v| {
                        if v.is_null() {
                            Json::Null
                        } else {
                            // SAFETY: variant objects and their names are static.
                            Json::from(unsafe { static_str((*v).name_ptr, (*v).name_len) })
                        }
                    })
                    .collect();
                json!({ "id": id, "name": name, "kind": "enum", "variants": variants })
            }
            TypeKind::Interface => json!({ "id": id, "name": name, "kind": "interface" }),
            _ => json!({ "id": id, "name": name, "kind": "unknown" }),
        }
    }

    /// A type as a JSON tree: `{"kind": "int"}`, `{"kind": "list", "of": ...}`,
    /// `{"kind": "class", "id": 3, "name": "Person"}`, ...
    pub fn describe_type(&self, ty: *const TypeObject, depth: usize) -> Json {
        if ty.is_null() || depth > 64 {
            return json!({ "kind": "unknown" });
        }
        // SAFETY: every type pointer in the tables is a static `TypeObject`.
        let t = unsafe { &*ty };
        let args = type_args(t);
        let arg = |i: usize| -> Json {
            args.get(i).map_or(json!({ "kind": "unknown" }), |&a| {
                self.describe_type(a, depth + 1)
            })
        };
        match t.kind {
            TypeKind::Null => json!({ "kind": "null" }),
            TypeKind::Bool => json!({ "kind": "bool" }),
            TypeKind::Int => json!({ "kind": "int" }),
            TypeKind::Float => json!({ "kind": "float" }),
            TypeKind::String => json!({ "kind": "string" }),
            TypeKind::Bytes => json!({ "kind": "bytes" }),
            TypeKind::Bigint => json!({ "kind": "bigint" }),
            TypeKind::Class | TypeKind::Enum => {
                let kind = if t.kind == TypeKind::Class {
                    "class"
                } else {
                    "enum"
                };
                let name = if t.class.is_null() {
                    ""
                } else {
                    // SAFETY: static class object and name.
                    unsafe { static_str((*t.class).name_ptr, (*t.class).name_len) }
                };
                json!({ "kind": kind, "id": self.type_id_of(t.class), "name": name })
            }
            TypeKind::Interface => {
                let name = if t.interface.is_null() {
                    ""
                } else {
                    // SAFETY: static interface object and name.
                    unsafe { static_str((*t.interface).name_ptr, (*t.interface).name_len) }
                };
                json!({ "kind": "interface", "name": name })
            }
            TypeKind::Array => json!({ "kind": "list", "of": arg(0) }),
            TypeKind::Map => json!({ "kind": "map", "key": arg(0), "value": arg(1) }),
            TypeKind::Optional => json!({ "kind": "optional", "of": arg(0) }),
            TypeKind::Tuple => {
                let items: Vec<Json> = (0..args.len()).map(arg).collect();
                json!({ "kind": "tuple", "items": items })
            }
            TypeKind::Union => {
                let members: Vec<Json> = (0..args.len()).map(arg).collect();
                json!({ "kind": "union", "members": members })
            }
            TypeKind::LiteralInt => {
                json!({ "kind": "literal", "value": (t.literal_payload as u64).cast_signed() })
            }
            TypeKind::LiteralBool => json!({ "kind": "literal", "value": t.literal_payload != 0 }),
            TypeKind::LiteralFloat => {
                json!({ "kind": "literal", "value": f64::from_bits(t.literal_payload as u64) })
            }
            TypeKind::LiteralString => {
                // SAFETY: literal strings are static bytes (`payload` = ptr, `tag` = len).
                let s = unsafe { static_str(t.literal_payload as *const u8, t.literal_tag) };
                json!({ "kind": "literal", "value": s })
            }
            TypeKind::Function => json!({ "kind": "function" }),
            TypeKind::Future => json!({ "kind": "future" }),
            TypeKind::Unknown => json!({ "kind": "unknown" }),
            TypeKind::Never => json!({ "kind": "never" }),
            TypeKind::Type => json!({ "kind": "type" }),
        }
    }
}

/// Type arguments of a type object (`list` element, `map` key and value, tuple
/// items, union members, `optional` inner).
pub fn type_args(t: &TypeObject) -> &'static [*const TypeObject] {
    // SAFETY: type argument arrays are static `.rodata` with `args_len` entries.
    unsafe { static_slice(t.args_ptr, t.args_len) }
}

/// Declared fields of a class (empty for `@@rust_type` classes).
pub fn class_fields(class: &ClassObject) -> &'static [FieldDesc] {
    // SAFETY: the field array is static `.rodata` with `field_count` entries when non-null.
    unsafe { static_slice(class.fields_ptr, class.field_count as usize) }
}

/// Variants of an enum class.
pub fn enum_variants(class: &ClassObject) -> &'static [*const EnumVariantObject] {
    // SAFETY: the variant array is static `.rodata` with `variant_count` entries.
    unsafe { static_slice(class.variants_ptr, class.variant_count) }
}

/// A class whose instances hold a Rust object (files, sockets, tokens, ...):
/// it has a slot but no declared fields. Such values need a handle (step 2).
pub fn is_opaque_class(class: &ClassObject) -> bool {
    class.field_count > 0 && class.fields_ptr.is_null()
}

/// Display name of a class, `package.Name` when the package is known.
pub fn class_name(class: *const ClassObject) -> String {
    if class.is_null() {
        return "<unknown class>".to_string();
    }
    // SAFETY: class objects and their strings are static `.rodata`.
    let (name, pkg) = unsafe {
        (
            static_str((*class).name_ptr, (*class).name_len),
            static_str((*class).package_ptr, (*class).package_len),
        )
    };
    if pkg.is_empty() || pkg == "user" {
        name.to_string()
    } else {
        format!("{pkg}.{name}")
    }
}
