//! `sap`: VM bridge for the 2 sync Rust helpers (`_jsonish_parse` and
//! `_remove_accents`) backing the pure-BAML SAP implementation in
//! `baml_std/sap/`.
//!
//! Also retains `empty_value` (used by `package_baml::json`) and
//! `shapes_reached` (used by `llm_shape::llm_shapes` for `ai.internal.prompt`
//! and `baml.json.schema` on the VM).

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use baml_type::Literal;
use bex_heap::TlabHolder;
use bex_sap::jsonish;
use bex_str::BexStr;
use bex_vm_types::{
    ArrayReadGuard, HeapPtr, MapReadGuard, RealizedTy, TypeHead,
    types::{InstanceRef, Object, Type, Value},
};
use indexmap::IndexMap;

use crate::{
    BexVm,
    errors::{VmInternalError, VmRustFnError},
    package_baml::{NativeCallResult, NativeFunction, NativeFunctionResult},
};

#[allow(
    unused_imports,
    unused_variables,
    unsafe_code,
    non_camel_case_types,
    non_snake_case,
    clippy::wildcard_imports,
    clippy::pub_underscore_fields,
    clippy::too_many_arguments,
    clippy::used_underscore_binding,
    clippy::elidable_lifetime_names,
    clippy::get_first,
    clippy::needless_lifetimes,
    clippy::redundant_closure_call,
    clippy::struct_excessive_bools
)]
mod generated {
    use super::*;
    include!(concat!(env!("OUT_DIR"), "/sapfunctions_generated.rs"));
}
pub use generated::*;

pub struct PackageSapImpl;

const KIND_STRING: usize = 0;
const KIND_NUMBER: usize = 1;
const KIND_BOOL: usize = 2;
const KIND_NULL: usize = 3;
const KIND_OBJECT: usize = 4;
const KIND_ARRAY: usize = 5;
const KIND_MARKDOWN: usize = 6;
const KIND_FIXED_JSON: usize = 7;
const KIND_ANY_OF: usize = 8;
const KIND_ERROR: usize = 9;

fn jsonish_item_ty(vm: &BexVm) -> RealizedTy {
    let class_ptr = vm.lang_object(::baml_base::lang_item!(Sap: _JsonishValue));
    let Object::Class(class) = vm.get_object(class_ptr) else {
        unreachable!("sap._JsonishValue is a class");
    };
    RealizedTy::Class(TypeHead::new(class_ptr, class.type_tag), Box::new([]))
}

#[allow(clippy::too_many_arguments)]
fn alloc_jsonish_node(
    vm: &mut BexVm,
    item_ty: &RealizedTy,
    id: i64,
    kind_idx: usize,
    complete: bool,
    text: &str,
    bool_val: bool,
    fix_count: i64,
    keys: Vec<Value>,
    items: Vec<Value>,
) -> Value {
    let enum_ptr = vm.lang_object(::baml_base::lang_item!(Sap: _JsonishKind));
    let kind = Value::object(vm.alloc_variant(enum_ptr, kind_idx));
    let text_val = Value::object(vm.alloc_string(text));
    let keys_val = Value::object(vm.alloc_array(RealizedTy::String, keys));
    let items_val = Value::object(vm.alloc_array(item_ty.clone(), items));
    copy::JsonishValue {
        id,
        kind,
        complete,
        text: text_val,
        bool_val,
        fix_count,
        keys: keys_val,
        items: items_val,
    }
    .to_value(vm)
}

fn convert_jsonish_value(
    vm: &mut BexVm,
    item_ty: &RealizedTy,
    val: &jsonish::Value<'_>,
    next_id: &mut i64,
) -> Value {
    let id = *next_id;
    *next_id += 1;

    match val {
        jsonish::Value::String(s, c) => alloc_jsonish_node(
            vm,
            item_ty,
            id,
            KIND_STRING,
            *c == jsonish::CompletionState::Complete,
            s,
            false,
            0,
            Vec::new(),
            Vec::new(),
        ),
        jsonish::Value::Number(n, c) => {
            let text = n.to_string();
            alloc_jsonish_node(
                vm,
                item_ty,
                id,
                KIND_NUMBER,
                *c == jsonish::CompletionState::Complete,
                &text,
                false,
                0,
                Vec::new(),
                Vec::new(),
            )
        }
        jsonish::Value::Boolean(b) => alloc_jsonish_node(
            vm,
            item_ty,
            id,
            KIND_BOOL,
            true,
            "",
            *b,
            0,
            Vec::new(),
            Vec::new(),
        ),
        jsonish::Value::Null => alloc_jsonish_node(
            vm,
            item_ty,
            id,
            KIND_NULL,
            true,
            "",
            false,
            0,
            Vec::new(),
            Vec::new(),
        ),
        jsonish::Value::Object(entries, c) => {
            let mut keys = Vec::with_capacity(entries.len());
            let mut items = Vec::with_capacity(entries.len());
            for (k, v) in entries {
                keys.push(Value::object(vm.alloc_string(k.as_ref())));
                items.push(convert_jsonish_value(vm, item_ty, v, next_id));
            }
            alloc_jsonish_node(
                vm,
                item_ty,
                id,
                KIND_OBJECT,
                *c == jsonish::CompletionState::Complete,
                "",
                false,
                0,
                keys,
                items,
            )
        }
        jsonish::Value::Array(elems, c) => {
            let mut items = Vec::with_capacity(elems.len());
            for v in elems {
                items.push(convert_jsonish_value(vm, item_ty, v, next_id));
            }
            alloc_jsonish_node(
                vm,
                item_ty,
                id,
                KIND_ARRAY,
                *c == jsonish::CompletionState::Complete,
                "",
                false,
                0,
                Vec::new(),
                items,
            )
        }
        jsonish::Value::Markdown(tag, inner, c) => {
            let child = convert_jsonish_value(vm, item_ty, inner, next_id);
            alloc_jsonish_node(
                vm,
                item_ty,
                id,
                KIND_MARKDOWN,
                *c == jsonish::CompletionState::Complete,
                tag,
                false,
                0,
                Vec::new(),
                vec![child],
            )
        }
        jsonish::Value::FixedJson(inner, fixes) => {
            let child = convert_jsonish_value(vm, item_ty, inner, next_id);
            #[allow(clippy::cast_possible_wrap)]
            let fix_count = fixes.len() as i64;
            alloc_jsonish_node(
                vm,
                item_ty,
                id,
                KIND_FIXED_JSON,
                *inner.completion_state() == jsonish::CompletionState::Complete,
                "",
                false,
                fix_count,
                Vec::new(),
                vec![child],
            )
        }
        jsonish::Value::AnyOf(choices, raw) => {
            let mut items = Vec::with_capacity(choices.len());
            for v in choices {
                items.push(convert_jsonish_value(vm, item_ty, v, next_id));
            }
            alloc_jsonish_node(
                vm,
                item_ty,
                id,
                KIND_ANY_OF,
                *val.completion_state() == jsonish::CompletionState::Complete,
                raw,
                false,
                0,
                Vec::new(),
                items,
            )
        }
    }
}

impl BamlPackageSap for PackageSapImpl {
    fn _jsonish_parse(
        vm: &mut BexVm,
        text: &BexStr,
        is_done: bool,
    ) -> Result<Value, VmRustFnError> {
        let item_ty = jsonish_item_ty(vm);
        let mut next_id = 0i64;
        let parsed = jsonish::parse(text.as_str(), jsonish::ParseOptions::default(), is_done);
        Ok(match parsed {
            Ok(val) => convert_jsonish_value(vm, &item_ty, &val, &mut next_id),
            Err(err) => {
                let msg = err.to_string();
                alloc_jsonish_node(
                    vm,
                    &item_ty,
                    0,
                    KIND_ERROR,
                    true,
                    &msg,
                    false,
                    0,
                    Vec::new(),
                    Vec::new(),
                )
            }
        })
    }

    fn _remove_accents(s: &BexStr) -> BexStr {
        use unicode_normalization::UnicodeNormalization;

        let s = s
            .as_str()
            .replace('ß', "ss")
            .replace('æ', "ae")
            .replace('Æ', "AE")
            .replace('ø', "o")
            .replace('Ø', "O")
            .replace('œ', "oe")
            .replace('Œ', "OE");

        let out: String = s
            .nfkd()
            .filter(|c| !unicode_normalization::char::is_combining_mark(*c))
            .collect();
        BexStr::from(out)
    }
}

// ─── Shared VM helpers still used by `llm_shape` and `package_baml::json` ────

const MAX_SHAPED_TYPES: usize = 1024;
type ReachOrigins = baml_type::template::TyTemplateOrigins<TypeHead>;

struct ShapeWalk<'vm> {
    vm: &'vm BexVm,
    seen_classes: HashSet<(TypeHead, Box<[RealizedTy]>)>,
    seen_aliases: HashSet<TypeHead>,
    shape_checked: HashMap<RealizedTy, bool>,
    ancestry: Vec<(TypeHead, Box<[RealizedTy]>)>,
    shapes: Vec<(RealizedTy, RealizedTy)>,
}

impl ShapeWalk<'_> {
    fn visit(&mut self, ty: &RealizedTy, origins: &ReachOrigins) -> Result<(), ()> {
        match ty {
            RealizedTy::Class(head, args) => self.visit_class(*head, args, origins),
            RealizedTy::Enum(_) => {
                let _ = self.visit_shaped(ty)?;
                Ok(())
            }
            RealizedTy::TypeAlias(head) => {
                if !self.seen_aliases.insert(*head) {
                    return Ok(());
                }
                let Object::TypeAlias(alias) = self.vm.get_object(head.ptr()) else {
                    return Ok(());
                };
                self.visit(
                    &alias.definition,
                    &ReachOrigins::opaque(self.ancestry.len()),
                )
            }
            RealizedTy::List(element) => self.visit(element, &origins.list_element()),
            RealizedTy::Tuple(elements) => {
                for (index, element) in elements.iter().enumerate() {
                    self.visit(element, &origins.tuple_element(index))?;
                }
                Ok(())
            }
            RealizedTy::Map { key, value } => {
                self.visit(key, &origins.map_key())?;
                self.visit(value, &origins.map_value())
            }
            RealizedTy::Union(members) => {
                for (index, member) in members.iter().enumerate() {
                    self.visit(member, &origins.union_member(index))?;
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }

    fn visit_class(
        &mut self,
        head: TypeHead,
        args: &[RealizedTy],
        origins: &ReachOrigins,
    ) -> Result<(), ()> {
        let Object::Class(class) = self.vm.get_object(head.ptr()) else {
            return Err(());
        };
        if args.len() != class.generic_param_count {
            return Err(());
        }
        let flat: Box<[RealizedTy]> = args
            .iter()
            .cloned()
            .map(RealizedTy::flatten_union)
            .collect();
        let identity = (head, flat);
        if self.visit_shaped(&RealizedTy::Class(head, identity.1.clone()))? {
            return Ok(());
        }
        if self.seen_classes.contains(&identity) {
            return Ok(());
        }
        for (index, (ancestor, ancestor_args)) in self.ancestry.iter().enumerate() {
            if *ancestor == head
                && origins.class_transform_expands(index, &head, ancestor_args.len())
            {
                return Err(());
            }
        }
        let Ok(class_fields) = class.buildable_fields() else {
            self.seen_classes.insert(identity);
            return Ok(());
        };
        let fields: Vec<RealizedTy> = class_fields
            .iter()
            .map(|field| self.vm.realize_field_ty(&field.field_template, &identity.1))
            .collect();
        self.seen_classes.insert(identity.clone());
        self.ancestry.push(identity);
        for (field, field_ty) in class_fields.iter().zip(&fields) {
            if field.skip {
                continue;
            }
            let field_origins =
                origins.through_field(&head, class.generic_param_count, &field.field_template);
            self.visit(field_ty, &field_origins)?;
        }
        let _ = self.ancestry.pop();
        Ok(())
    }

    fn visit_shaped(&mut self, ty: &RealizedTy) -> Result<bool, ()> {
        if let Some(&shaped) = self.shape_checked.get(ty) {
            return Ok(shaped);
        }
        let shape = crate::llm_shape::llm_shape(self.vm, ty).map_err(|_| ())?;
        self.shape_checked.insert(ty.clone(), shape.is_some());
        let Some(shape) = shape else {
            return Ok(false);
        };
        if self.shapes.len() >= MAX_SHAPED_TYPES {
            return Err(());
        }
        self.shapes.push((ty.clone(), shape.clone()));
        self.visit(&shape, &ReachOrigins::opaque(self.ancestry.len()))?;
        Ok(true)
    }
}

/// The shaped types `ty` reaches, with their shapes; none when the target cannot be modeled.
pub(crate) fn shapes_reached(vm: &BexVm, ty: &RealizedTy) -> Vec<(RealizedTy, RealizedTy)> {
    let mut walk = ShapeWalk {
        vm,
        seen_classes: HashSet::new(),
        seen_aliases: HashSet::new(),
        shape_checked: HashMap::new(),
        ancestry: Vec::new(),
        shapes: Vec::new(),
    };
    if walk.visit(ty, &ReachOrigins::root()).is_ok() {
        walk.shapes
    } else {
        Vec::new()
    }
}

/// The empty value of `ty`: used by `package_baml::json` for `@sap.Skip` fields under `Naming.Aliased`.
pub(super) fn empty_value(
    vm: &mut BexVm,
    ty: &RealizedTy,
    within: &mut Vec<HeapPtr>,
) -> Result<Option<Value>, VmRustFnError> {
    Ok(Some(match ty {
        RealizedTy::Null | RealizedTy::Unknown => Value::NULL,
        RealizedTy::Int => Value::int(0),
        RealizedTy::Bigint => vm.try_alloc_bigint(Arc::new(num_bigint::BigInt::default()))?,
        RealizedTy::Float => vm.float_value(0.0),
        RealizedTy::Bool => Value::bool(false),
        RealizedTy::String => Value::object(vm.alloc_string("")),
        RealizedTy::Uint8Array => Value::object(vm.alloc_uint8array(Vec::new())),
        RealizedTy::Literal(literal, _) => match literal {
            Literal::Int(n) => vm.int_value(*n),
            Literal::Bigint(n) => vm.try_alloc_bigint(Arc::new(n.clone()))?,
            Literal::Float(text) => match text.parse::<f64>() {
                Ok(f) => vm.float_value(f),
                Err(_) => return Ok(None),
            },
            Literal::String(s) => Value::object(vm.alloc_string(s.as_str())),
            Literal::Bool(b) => Value::bool(*b),
        },
        RealizedTy::List(element) => Value::object(vm.alloc_array((**element).clone(), Vec::new())),
        RealizedTy::Map { key, value } => {
            Value::object(vm.alloc_map((**key).clone(), (**value).clone(), IndexMap::new()))
        }
        RealizedTy::Tuple(elements) => {
            let mut items = Vec::with_capacity(elements.len());
            for element in elements {
                let Some(item) = empty_value(vm, element, within)? else {
                    return Ok(None);
                };
                items.push(item);
            }
            let tuple = bex_vm_types::Tuple::new(elements.to_vec(), items).map_err(|err| {
                VmInternalError::SapValue {
                    message: format!("a parsed tuple does not fit its target: {err}"),
                }
            })?;
            Value::object(vm.tlab.alloc_tuple(tuple))
        }
        RealizedTy::Enum(head) => {
            let Object::Enum(enm) = vm.get_object(head.ptr()) else {
                return Ok(None);
            };
            let Some(index) = enm.variants.iter().position(|variant| !variant.skip) else {
                return Ok(None);
            };
            Value::object(vm.alloc_variant(head.ptr(), index))
        }
        RealizedTy::EnumVariant(head, name) => {
            let Object::Enum(enm) = vm.get_object(head.ptr()) else {
                return Ok(None);
            };
            let Some(index) = enm
                .variants
                .iter()
                .position(|variant| variant.name == name.as_str())
            else {
                return Ok(None);
            };
            Value::object(vm.alloc_variant(head.ptr(), index))
        }
        RealizedTy::Union(members) => {
            if members
                .iter()
                .any(|member| matches!(member, RealizedTy::Null))
            {
                Value::NULL
            } else {
                let mut found = None;
                for member in members {
                    if let Some(value) = empty_value(vm, member, within)? {
                        found = Some(value);
                        break;
                    }
                }
                return Ok(found);
            }
        }
        RealizedTy::Class(head, type_args) => {
            let class = head.ptr();
            if within.contains(&class) {
                return Ok(None);
            }
            let Object::Class(declaration) = vm.get_object(class) else {
                return Ok(None);
            };
            if declaration.media.is_some() {
                return Ok(None);
            }
            let Ok(declared) = declaration.buildable_fields() else {
                return Ok(None);
            };
            let templates: Vec<_> = declared
                .iter()
                .map(|field| field.field_template.clone())
                .collect();
            within.push(class);
            let mut values = Vec::with_capacity(templates.len());
            for template in &templates {
                let field_ty = vm.realize_field_ty(template, type_args);
                let Some(value) = empty_value(vm, &field_ty, within)? else {
                    within.pop();
                    return Ok(None);
                };
                values.push(value);
            }
            within.pop();
            Value::object(
                vm.tlab
                    .alloc_instance_with_type_args(class, type_args.clone(), values),
            )
        }
        RealizedTy::TypeAlias(head) => {
            let alias = head.ptr();
            if within.contains(&alias) {
                return Ok(None);
            }
            let Object::TypeAlias(declaration) = vm.get_object(alias) else {
                return Ok(None);
            };
            let definition = declaration.definition.clone();
            within.push(alias);
            let value = empty_value(vm, &definition, within)?;
            within.pop();
            return Ok(value);
        }
        RealizedTy::Function { .. }
        | RealizedTy::Future(..)
        | RealizedTy::Interface(..)
        | RealizedTy::Type
        | RealizedTy::Resource
        | RealizedTy::PromptAst
        | RealizedTy::Never => return Ok(None),
    }))
}
