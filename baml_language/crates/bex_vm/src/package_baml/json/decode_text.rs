use std::sync::Arc;

use baml_type::ConcreteMediaKind;
use bex_heap::TlabHolder;
use bex_vm_types::{BexStr, Object, RealizedTy, TypeHead, Value, types::Array};

use super::{
    MediaFields,
    plan::Plans,
    text::{Entries, Parser, Reader, Stop},
    union::{Candidates, Keys, Kind},
};
use crate::BexVm;

pub(super) fn decode(
    vm: &mut BexVm,
    text: &str,
    ty: &RealizedTy,
    plans: &mut Plans,
) -> Option<Value> {
    let mut decoder = TextDecoder {
        parser: Parser {
            reader: Reader::new(text),
            json: super::json_alias_ty(vm),
        },
        plans,
        slow_path_only: false,
    };
    let value = decoder.value(vm, ty).ok()?;
    decoder.parser.reader.finish().ok()?;
    Some(value)
}

struct TextDecoder<'a, 'p> {
    parser: Parser<'a>,
    plans: &'p mut Plans,
    slow_path_only: bool,
}

impl TextDecoder<'_, '_> {
    fn value(&mut self, vm: &mut BexVm, ty: &RealizedTy) -> Result<Value, Stop> {
        let reader = &mut self.parser.reader;
        match ty {
            RealizedTy::Null => reader.null().map(|()| Value::NULL),
            RealizedTy::Bool => reader.bool().map(Value::bool),
            RealizedTy::Int => Ok(vm.int_value(reader.number()?.as_i64().ok_or(Stop)?)),
            RealizedTy::Bigint => {
                let bigint = self.bigint()?;
                vm.try_alloc_bigint(Arc::new(bigint)).map_err(|_| Stop)
            }
            RealizedTy::Float => {
                let float = reader.number()?.as_f64().ok_or(Stop)?;
                Ok(vm.float_value(float))
            }
            RealizedTy::String => {
                let text = reader.string()?;
                Ok(Value::object(vm.alloc_string(text)))
            }
            RealizedTy::List(element) => self.list(vm, element),
            RealizedTy::Tuple(slots) => self.tuple(vm, slots),
            RealizedTy::Map { key, value } => self.map(vm, key, value),
            RealizedTy::TypeAlias(head) if vm.stdlib_heads().is_json_alias(*head) => {
                self.parser.value(vm)
            }
            RealizedTy::TypeAlias(_) => self.alias(vm, ty),
            RealizedTy::Class(head, type_args) => match super::json_media(vm, *head) {
                Some(kind) => self.media(vm, kind, *head),
                None => self.class(vm, *head, type_args),
            },
            RealizedTy::Enum(head) => {
                let variant = reader.string()?;
                let index = super::variant_named(vm, *head, variant, self.plans.naming)
                    .ok()
                    .flatten()
                    .ok_or(Stop)?;
                Ok(Value::object(vm.alloc_variant(head.ptr(), index)))
            }
            RealizedTy::EnumVariant(head, name) => {
                let variant = reader.string()?;
                let index = super::variant_written_as(vm, *head, name, variant, self.plans.naming)
                    .ok_or(Stop)?;
                Ok(Value::object(vm.alloc_variant(head.ptr(), index)))
            }
            RealizedTy::Union(members) => self.union(vm, members),
            RealizedTy::Literal(literal, _) => self.literal(vm, literal),
            RealizedTy::Unknown => self.parser.value(vm),
            RealizedTy::Interface(..)
            | RealizedTy::Uint8Array
            | RealizedTy::Resource
            | RealizedTy::PromptAst
            | RealizedTy::Function { .. }
            | RealizedTy::Future(..)
            | RealizedTy::Never
            | RealizedTy::Type => Err(Stop),
        }
    }

    fn list(&mut self, vm: &mut BexVm, element: &RealizedTy) -> Result<Value, Stop> {
        self.parser.reader.open_array()?;
        let mut items = Vec::new();
        while self.parser.reader.next_element(items.is_empty())? {
            items.push(self.value(vm, element)?);
        }
        Ok(Value::object(
            vm.alloc(Object::Array(Array::new(element.clone(), items))),
        ))
    }

    fn tuple(&mut self, vm: &mut BexVm, slots: &[RealizedTy]) -> Result<Value, Stop> {
        self.parser.reader.open_array()?;
        let mut items = Vec::with_capacity(slots.len());
        for slot in slots {
            if !self.parser.reader.next_element(items.is_empty())? {
                return Err(Stop);
            }
            items.push(self.value(vm, slot)?);
        }
        if self.parser.reader.next_element(items.is_empty())? {
            return Err(Stop);
        }
        let tuple = bex_vm_types::Tuple::new(slots.to_vec(), items)
            .unwrap_or_else(|_| unreachable!("one element is read per slot"));
        Ok(Value::object(vm.tlab.alloc_tuple(tuple)))
    }

    fn alias(&mut self, vm: &mut BexVm, ty: &RealizedTy) -> Result<Value, Stop> {
        let mut members = Vec::new();
        super::alias_members(vm, ty, &mut Vec::new(), &mut members);
        match members.as_slice() {
            [] => Err(Stop),
            [member] => self.value(vm, member),
            members => self.union(vm, members),
        }
    }

    fn union(&mut self, vm: &mut BexVm, members: &[RealizedTy]) -> Result<Value, Stop> {
        let first = self.parser.reader.peek().ok_or(Stop)?;
        if let Some(other) = super::union::other_than_null(members) {
            return if first == b'n' {
                self.parser.reader.null().map(|()| Value::NULL)
            } else {
                self.value(vm, other)
            };
        }
        if super::union::union_tags(vm, members, self.plans).is_some() {
            self.slow_path_only = true;
            return Err(Stop);
        }
        let kind = Kind::of_text(first);
        let start = self.parser.reader.mark();
        let candidates = Candidates::of(vm, members, kind);
        let scanned = if candidates.counts_keys() {
            let keys = self.parser.reader.object_keys()?;
            self.parser.reader.reset(start);
            Some(keys)
        } else {
            None
        };
        let keys = scanned.as_deref().map(Keys::Text);
        for index in candidates.order(vm, members, self.plans, keys.as_ref()) {
            match self.value(vm, &members[index]) {
                Ok(value) => return Ok(value),
                Err(Stop) if self.slow_path_only => return Err(Stop),
                Err(Stop) => self.parser.reader.reset(start),
            }
        }
        Err(Stop)
    }

    fn bigint(&mut self) -> Result<num_bigint::BigInt, Stop> {
        let reader = &mut self.parser.reader;
        let bigint = match reader.peek() {
            Some(b'"') => super::parse_decimal_bigint(reader.string()?),
            _ => reader.number()?.as_bigint(),
        };
        bigint.ok_or(Stop)
    }

    fn literal(&mut self, vm: &mut BexVm, literal: &baml_type::Literal) -> Result<Value, Stop> {
        let reader = &mut self.parser.reader;
        match literal {
            baml_type::Literal::Bool(expected) => match reader.bool()? {
                actual if actual == *expected => Ok(Value::bool(actual)),
                _ => Err(Stop),
            },
            baml_type::Literal::String(expected) => {
                if reader.string()? != expected.as_str() {
                    return Err(Stop);
                }
                Ok(Value::object(vm.alloc_string(expected.as_str())))
            }
            baml_type::Literal::Int(expected) => match reader.number()?.as_i64() {
                Some(actual) if actual == *expected => Ok(vm.int_value(actual)),
                _ => Err(Stop),
            },
            baml_type::Literal::Float(expected) => {
                let actual = reader.number()?.as_f64().ok_or(Stop)?;
                match expected.parse::<f64>() {
                    Ok(expected) if (expected - actual).abs() < f64::EPSILON => {
                        Ok(vm.float_value(actual))
                    }
                    _ => Err(Stop),
                }
            }
            baml_type::Literal::Bigint(expected) => {
                let actual = self.bigint()?;
                if actual != *expected {
                    return Err(Stop);
                }
                vm.try_alloc_bigint(Arc::new(actual)).map_err(|_| Stop)
            }
        }
    }

    fn map(&mut self, vm: &mut BexVm, key: &RealizedTy, value: &RealizedTy) -> Result<Value, Stop> {
        if !baml_type::normalize::is_string_key(key.as_ty(), vm) {
            return Err(Stop);
        }
        let any_key = matches!(key, RealizedTy::String);
        self.parser.reader.open_object()?;
        let mut entries = Entries::default();
        while let Some(written) = self.parser.reader.next_key(entries.is_empty())? {
            if !any_key && !super::key_fits(vm, written, key) {
                return Err(Stop);
            }
            let written = BexStr::from(written);
            let decoded = self.value(vm, value)?;
            entries.insert(written, decoded);
        }
        Ok(entries.alloc(vm, key.clone(), value.clone()))
    }

    fn class(
        &mut self,
        vm: &mut BexVm,
        head: TypeHead,
        type_args: &[RealizedTy],
    ) -> Result<Value, Stop> {
        self.parser.reader.open_object()?;
        let plan = self.plans.class(vm, head, type_args).map_err(|_| Stop)?;
        if plan.reads_rest() {
            self.slow_path_only = true;
            return Err(Stop);
        }
        let mut slots: Vec<Option<Value>> = vec![None; plan.fields.len()];
        let mut first = true;
        while let Some(key) = self.parser.reader.next_key(first)? {
            first = false;
            let (field, others) = {
                let mut fields = plan.fields_named(key);
                let field = fields.next();
                (field, fields.collect::<Vec<usize>>())
            };
            let Some(field) = field else {
                self.parser.reader.skip_value()?;
                continue;
            };
            let start = self.parser.reader.mark();
            slots[field] = Some(self.value(vm, &plan.fields[field].ty)?);
            for other in others {
                let end = self.parser.reader.mark();
                self.parser.reader.reset(start);
                slots[other] = Some(self.value(vm, &plan.fields[other].ty)?);
                self.parser.reader.reset(end);
            }
        }
        let mut values = Vec::with_capacity(slots.len());
        for (field, slot) in plan.fields.iter().zip(slots) {
            let value = if !field.shown {
                super::super::sap::empty_value(vm, &field.ty, &mut Vec::new())
                    .ok()
                    .flatten()
                    .ok_or(Stop)?
            } else if let Some(value) = slot {
                value
            } else if field.may_be_absent {
                Value::NULL
            } else {
                return Err(Stop);
            };
            values.push(value);
        }
        Ok(Value::object(vm.tlab.alloc_instance_with_type_args(
            plan.class,
            plan.type_args.clone(),
            values,
        )))
    }

    fn media(
        &mut self,
        vm: &mut BexVm,
        kind: ConcreteMediaKind,
        head: TypeHead,
    ) -> Result<Value, Stop> {
        let reader = &mut self.parser.reader;
        reader.open_object()?;
        let mut fields = MediaFields::default();
        let mut first = true;
        while let Some(key) = reader.next_key(first)? {
            first = false;
            let slot = match key {
                "kind" => &mut fields.kind,
                "source" => &mut fields.source,
                "value" => &mut fields.value,
                "mime" => &mut fields.mime,
                "name" => &mut fields.name,
                _ => {
                    reader.skip_value()?;
                    continue;
                }
            };
            *slot = if reader.peek() == Some(b'"') {
                Some(reader.string()?.to_owned())
            } else {
                reader.skip_value()?;
                None
            };
        }
        super::build_media(vm, &fields, kind, head).map_err(|_| Stop)
    }
}
