#[allow(
    dead_code,
    non_snake_case,
    unreachable_pub,
    unused_imports,
    unused_variables,
    unused_parens,
    clippy::all,
    clippy::wildcard_imports,
    clippy::pub_underscore_fields,
    clippy::used_underscore_binding,
    clippy::redundant_closure_for_method_calls,
    clippy::redundant_clone,
    clippy::used_underscore_items,
    clippy::implicit_clone
)]
pub mod io {
    use std::sync::Arc;

    pub use bex_heap::{AccessError, BexClass, BexValue, BuiltinClass, PermitProof};
    pub use bex_vm_types::{ObjectType, SysOp, types::Type};
    pub use sys_types::generated::owned;
    pub use sys_types::{
        AsBexExternalValue, BexExternalValue, BexHeap, CallId, OpError, SysOpContext, SysOpFn,
        SysOpOutput, SysOpResult, VmBamlError, VmInternalError, VmPanic, VmRustFnError,
    };

    include!(concat!(env!("OUT_DIR"), "/io_generated.rs"));
}

#[allow(
    dead_code,
    unreachable_pub,
    non_snake_case,
    unused_imports,
    unused_variables,
    clippy::all,
    clippy::redundant_closure_for_method_calls,
    clippy::used_underscore_binding,
    clippy::used_underscore_items
)]
mod io_adapter {
    use std::{future::Future, pin::Pin, sync::Arc};

    #[allow(unused_imports)]
    pub use bex_external_types::BexExternalAdt;
    pub use bex_heap::{BexValue, HeapPermitManager};
    pub use sys_types::{
        AsBexExternalValue, BexExternalValue, BexHeap, CallId, OpValue, SysOpContext, SysOpFn,
        SysOpResult, runtime_io::*,
    };

    use super::io::SysOps;

    include!(concat!(env!("OUT_DIR"), "/io_adapter.rs"));
}
pub use io_adapter::build_runtime_io;

mod json_defs;
pub mod output_format;

fn lookup_llm_function<'a>(
    function_name: &str,
    llm_functions: &'a std::collections::HashMap<String, LlmFunctionInfo>,
) -> sys_types::ResolveOutcome<'a, LlmFunctionInfo> {
    sys_types::resolve_name(llm_functions, function_name)
}

fn llm_function_lookup_error(
    function_name: &str,
    outcome: &sys_types::ResolveOutcome<'_, LlmFunctionInfo>,
) -> VmRustFnError {
    match outcome {
        sys_types::ResolveOutcome::Found(_, _) => {
            VmInternalError::BridgeFailure {
                message: format!(
                    "llm_function_lookup_error called with a Found \
                     outcome for `{function_name}`"
                ),
            }
            .into()
        }
        sys_types::ResolveOutcome::NotFound => VmBamlError::InvalidArgument {
            message: format!("LLM function not found: {function_name}"),
        }
        .into(),
        sys_types::ResolveOutcome::Ambiguous => VmBamlError::InvalidArgument {
            message: format!(
                "LLM function name `{function_name}` is ambiguous: two or more \
                 namespaced functions end with `.{function_name}`. Pass a fully \
                 qualified name (e.g. `<pkg>.<ns>.{function_name}`) to disambiguate."
            ),
        }
        .into(),
    }
}

impl<T> io::IoNamespaceJson for T {
    fn _schema(
        &self,
        _heap: &std::sync::Arc<BexHeap>,
        _call_id: CallId,
        t: ::sys_types::SapTy,
        aliased: bool,
        ctx: &SysOpContext,
    ) -> SysOpOutput<BexExternalValue> {
        match schema::json_schema(&t, ctx, ::sys_types::JsonNaming::new(aliased)) {
            Ok(value) => SysOpOutput::ok(schema::json_to_bex(value)),
            Err(message) => SysOpOutput::err(VmBamlError::Unsupported { message }),
        }
    }
}

impl<T> io::IoNamespaceFuture for T {
    fn _task_report(
        &self,
        _heap: &std::sync::Arc<BexHeap>,
        _call_id: CallId,
        _future_id: i64,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<String> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "task report".to_string(),
            message: "only the engine can read a task's stack".to_string(),
        })
    }

    fn _task_stack(
        &self,
        _heap: &std::sync::Arc<BexHeap>,
        _call_id: CallId,
        _future_id: i64,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<Option<BexExternalValue>> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "task report".to_string(),
            message: "only the engine can read a task's stack".to_string(),
        })
    }
}

impl<T> io::IoNamespaceSync for T {
    fn _wait(
        &self,
        _heap: &std::sync::Arc<BexHeap>,
        _call_id: CallId,
        ticket: io::owned::sync::Ticket,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<()> {
        let waiter = ticket;
        SysOpOutput::async_op(async move {
            waiter.granted().await;
            Ok(())
        })
    }

    fn _wait_permit(
        &self,
        _heap: &std::sync::Arc<BexHeap>,
        _call_id: CallId,
        permit: io::owned::sync::Permit,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<()> {
        SysOpOutput::async_op(async move {
            permit.wait().await;
            Ok(())
        })
    }
}

mod schema {
    use std::collections::HashSet;

    use ::sys_types::SapTy;
    use baml_type::json_inhabit::{JsonInhabitance, JsonStatus};
    use bex_external_types::BexExternalValue;
    use indexmap::IndexMap;
    use serde_json::{Value, json};
    use sys_types::{JsonNaming, SysOpContext};

    use crate::json_defs::{ContextDefs, Reader, llm_shape, llm_shape_hint, map_keys};

    fn json_alias_ty<L: Clone>() -> baml_type::WireTy<L> {
        baml_type::RealizedTy::TypeAlias(baml_type::WireHead::Static(
            baml_type::TypeName::from_dotted_path(baml_base::qualified_name::BAML_JSON_JSON),
        ))
    }

    pub(super) fn json_to_bex(value: Value) -> BexExternalValue {
        match value {
            Value::Null => BexExternalValue::Null,
            Value::Bool(value) => BexExternalValue::Bool(value),
            Value::Number(value) => match value.as_i64() {
                Some(value) => BexExternalValue::Int(value),
                None => BexExternalValue::Float(value.as_f64().unwrap_or_default()),
            },
            Value::String(value) => BexExternalValue::String(value.into()),
            Value::Array(items) => BexExternalValue::Array {
                element_type: json_alias_ty(),
                items: items.into_iter().map(json_to_bex).collect(),
            },
            Value::Object(entries) => BexExternalValue::Map {
                key_type: baml_type::RealizedTy::string(),
                value_type: json_alias_ty(),
                entries: entries
                    .into_iter()
                    .map(|(key, value)| (key, json_to_bex(value)))
                    .collect(),
            },
        }
    }

    pub(super) fn json_schema(
        ty: &SapTy,
        ctx: &SysOpContext,
        naming: JsonNaming,
    ) -> Result<Value, String> {
        let defs = ContextDefs {
            ctx,
            reader: Reader::Schema,
        };
        let analysis = JsonInhabitance::of(ty, &defs, naming).map_err(|e| e.error)?;
        match analysis.status(ty) {
            JsonStatus::Json => {}
            JsonStatus::NoJson => {
                return Err(format!(
                    "json_schema: no value of `{ty}` has a JSON form: {}",
                    analysis.witness(ty).reason()
                ));
            }
            JsonStatus::Empty => {
                return Err(format!("json_schema: `{ty}` has no values"));
            }
        }

        let mut builder = SchemaBuilder {
            ctx,
            naming,
            analysis: &analysis,
            keys: IndexMap::new(),
            definitions: serde_json::Map::new(),
            building: HashSet::new(),
            referenced: HashSet::new(),
            shaping: HashSet::new(),
        };

        let (mut root, root_class) = match ty {
            SapTy::Class(head, _)
                if llm_shape(ctx, ty).is_none()
                    && class_media(ctx, head)
                        .is_none_or(|kind| kind == baml_type::MediaKind::Generic) =>
            {
                let id = DefId::Class(head.clone());
                builder.building.insert(id.clone());
                let schema = builder.definition(&id)?;
                builder.building.remove(&id);
                (schema, Some(id))
            }
            _ => (builder.emit(ty)?, None),
        };

        if let Some(id) = root_class
            && builder.referenced.contains(&id)
        {
            let key = builder.definition_key(&id);
            builder.definitions.insert(key, root.clone());
        }

        if !builder.definitions.is_empty() {
            let Value::Object(root_object) = &mut root else {
                return Err("json_schema: schema root must be a JSON object".to_string());
            };
            root_object.insert("$defs".to_string(), Value::Object(builder.definitions));
        }
        Ok(root)
    }

    pub(super) fn reaches_media(ty: &SapTy, ctx: &SysOpContext) -> Result<bool, String> {
        fn walk(
            ty: &SapTy,
            ctx: &SysOpContext,
            analysis: &JsonInhabitance<::sys_types::DefKey>,
            seen: &mut HashSet<DefId>,
        ) -> bool {
            if analysis.status(ty) != JsonStatus::Json {
                return false;
            }
            if let Some(shape) = llm_shape(ctx, ty) {
                return seen.insert(DefId::Shaped(ty.clone())) && walk(shape, ctx, analysis, seen);
            }
            match ty {
                SapTy::Class(head, _) if class_media(ctx, head).is_some() => true,
                SapTy::Union(members) => members
                    .iter()
                    .any(|member| walk(member, ctx, analysis, seen)),
                SapTy::List(inner) | SapTy::Map { value: inner, .. } => {
                    walk(inner, ctx, analysis, seen)
                }
                SapTy::Tuple(elements) => elements
                    .iter()
                    .any(|element| walk(element, ctx, analysis, seen)),
                SapTy::Class(head, _) => {
                    if !seen.insert(DefId::Class(head.clone())) {
                        return false;
                    }
                    find_class_definition(ctx, head).is_some_and(|class_def| {
                        let sys_types::ClassDefinitionBody::Fields(fields) = &class_def.body else {
                            return false;
                        };
                        fields
                            .iter()
                            .filter(|field| !field.skip)
                            .any(|field| walk(&field.field_type, ctx, analysis, seen))
                    })
                }
                SapTy::TypeAlias(head) => {
                    if !seen.insert(DefId::Alias(head.clone())) {
                        return false;
                    }
                    find_type_alias_definition(ctx, head)
                        .is_some_and(|target| walk(target, ctx, analysis, seen))
                }
                _ => false,
            }
        }
        let defs = ContextDefs {
            ctx,
            reader: Reader::Schema,
        };
        let analysis = JsonInhabitance::of(ty, &defs, JsonNaming::Aliased).map_err(|e| e.error)?;
        Ok(walk(ty, ctx, &analysis, &mut HashSet::new()))
    }

    const BIGINT_PATTERN: &str = "^-?(0|[1-9][0-9]*)$";

    #[derive(Clone, PartialEq, Eq, Hash, Debug)]
    enum DefId {
        Class(::sys_types::DefKey),
        Alias(::sys_types::DefKey),
        Shaped(SapTy),
    }

    fn may_be_absent(ty: &SapTy, ctx: &SysOpContext) -> bool {
        baml_type::accepts_null::accepts_null(ty.as_ty(), &|head| {
            find_type_alias_definition(ctx, head).map(|target| target.as_ty().clone())
        })
    }

    fn literal_schema(lit: &baml_base::Literal) -> Value {
        use baml_base::Literal;
        match lit {
            Literal::Int(i) => json!({ "type": "integer", "const": i }),
            Literal::Bigint(n) => json!({ "type": "string", "const": n.to_string() }),
            Literal::String(s) => json!({ "type": "string", "const": s }),
            Literal::Bool(b) => json!({ "type": "boolean", "const": b }),
            Literal::Float(_) => unreachable!("the schema reader rejects a float literal"),
        }
    }

    fn enum_schema(enum_def: &sys_types::EnumDefinition, naming: JsonNaming) -> Option<Value> {
        let variants: Vec<Value> = shown_variants(enum_def, naming)
            .map(|(key, _)| json!(key))
            .collect();
        if variants.is_empty() {
            return None;
        }
        let mut schema = json!({ "type": "string", "enum": variants });
        describe(&mut schema, enum_documentation(enum_def, naming));
        Some(schema)
    }

    fn shown_variants(
        enum_def: &sys_types::EnumDefinition,
        naming: JsonNaming,
    ) -> impl Iterator<Item = (&str, &sys_types::EnumVariantDefinition)> {
        enum_def
            .declared_variants
            .iter()
            .filter(move |variant| naming.shows(variant.skip))
            .map(move |variant| {
                (
                    naming.key(
                        &variant.name,
                        variant.alias.as_deref(),
                        variant.json_rename.as_deref(),
                    ),
                    variant,
                )
            })
    }

    fn media_schema(kind: baml_type::MediaKind) -> Value {
        json!({
            "type": "object",
            "properties": {
                "kind": { "type": "string", "const": kind.tag_str() },
                "source": { "type": "string", "enum": ["url", "base64"] },
                "value": { "type": "string" },
                "mime": { "type": ["string", "null"] },
                "name": { "type": "string" },
            },
            "required": ["kind", "source", "value", "mime"],
        })
    }

    struct SchemaBuilder<'a, 'b> {
        ctx: &'a SysOpContext,
        naming: JsonNaming,
        analysis: &'b JsonInhabitance<::sys_types::DefKey>,
        keys: IndexMap<DefId, String>,
        definitions: serde_json::Map<String, Value>,
        building: HashSet<DefId>,
        referenced: HashSet<DefId>,
        shaping: HashSet<SapTy>,
    }

    impl SchemaBuilder<'_, '_> {
        fn emit(&mut self, ty: &SapTy) -> Result<Value, String> {
            debug_assert_eq!(self.analysis.status(ty), JsonStatus::Json);
            if let Some(shape) = llm_shape(self.ctx, ty) {
                return self.shaped(ty, shape);
            }
            match ty {
                SapTy::Union(_) => {
                    let flat = ty.union_members();
                    self.union_schema(&flat)
                }
                SapTy::List(inner) => Ok(match self.analysis.status(inner) {
                    JsonStatus::Json => json!({ "type": "array", "items": self.emit(inner)? }),
                    JsonStatus::Empty => json!({ "type": "array", "maxItems": 0 }),
                    JsonStatus::NoJson => unreachable!("a list of `NoJson` is `NoJson`"),
                }),
                SapTy::Tuple(elements) => {
                    let prefix_items = elements
                        .iter()
                        .map(|element| self.emit(element))
                        .collect::<Result<Vec<_>, _>>()?;
                    Ok(json!({
                        "type": "array",
                        "prefixItems": prefix_items,
                        "items": false,
                        "minItems": elements.len(),
                        "maxItems": elements.len(),
                    }))
                }
                SapTy::Map { key, value } => {
                    let keys = map_keys(key)?;
                    let mut schema = match self.analysis.status(value) {
                        JsonStatus::Json => json!({
                            "type": "object",
                            "additionalProperties": self.emit(value)?,
                        }),
                        JsonStatus::Empty => {
                            json!({ "type": "object", "additionalProperties": false })
                        }
                        JsonStatus::NoJson => unreachable!("a map of `NoJson` is `NoJson`"),
                    };
                    if let (Some(keys), Value::Object(object)) = (keys, &mut schema) {
                        object.insert("propertyNames".to_string(), json!({ "enum": keys }));
                    }
                    Ok(schema)
                }
                SapTy::Class(head, _)
                    if let Some(kind) = class_media(self.ctx, head)
                        && kind != baml_type::MediaKind::Generic =>
                {
                    Ok(media_schema(kind))
                }
                SapTy::Class(head, _) => self.reference(&DefId::Class(head.clone())),
                SapTy::TypeAlias(head) => self.reference(&DefId::Alias(head.clone())),
                SapTy::Int => Ok(json!({
                    "type": "integer",
                    "minimum": baml_type::int::MIN,
                    "maximum": baml_type::int::MAX,
                })),
                SapTy::Bigint => Ok(json!({ "type": "string", "pattern": BIGINT_PATTERN })),
                SapTy::Float => Ok(json!({ "type": "number" })),
                SapTy::String => Ok(json!({ "type": "string" })),
                SapTy::Bool => Ok(json!({ "type": "boolean" })),
                SapTy::Null => Ok(json!({ "type": "null" })),
                SapTy::Literal(lit, _) => Ok(literal_schema(lit)),
                SapTy::Enum(head) => {
                    let enum_def = find_enum_definition(self.ctx, head).ok_or_else(|| {
                        format!("json_schema: unknown enum `{}`", head.display_name())
                    })?;
                    enum_schema(enum_def, self.naming).ok_or_else(|| {
                        unreachable!("an enum that names no variant has no JSON form")
                    })
                }
                SapTy::EnumVariant(head, name) => {
                    let variant = find_enum_definition(self.ctx, head)
                        .and_then(|enum_def| {
                            enum_def
                                .declared_variants
                                .iter()
                                .find(|variant| variant.name == name.as_str())
                        })
                        .ok_or_else(|| {
                            format!(
                                "json_schema: enum `{}` has no variant `{name}`",
                                head.display_name()
                            )
                        })?;
                    Ok(json!({
                        "type": "string",
                        "const": self.naming.key(
                            &variant.name,
                            variant.alias.as_deref(),
                            variant.json_rename.as_deref(),
                        ),
                    }))
                }
                _ => unreachable!("`{ty}` has no JSON form, so it is never emitted"),
            }
        }

        fn shaped(&mut self, ty: &SapTy, shape: &SapTy) -> Result<Value, String> {
            if !self.shaping.insert(ty.clone()) {
                return Err(format!(
                    "json_schema: the `baml.FromLlmOutput` shape of `{ty}` holds `{ty}` itself"
                ));
            }
            let schema = self.emit(shape);
            self.shaping.remove(ty);
            let mut schema = schema?;
            describe(&mut schema, llm_shape_hint(self.ctx, ty));
            Ok(schema)
        }

        fn union_schema(&mut self, members: &[&SapTy]) -> Result<Value, String> {
            let mut has_null = false;
            let mut kept = Vec::new();
            for member in members {
                if member.is_null() {
                    has_null = true;
                } else if self.analysis.status(member) == JsonStatus::Json {
                    kept.push(*member);
                }
            }
            let mut schemas = kept
                .into_iter()
                .map(|member| self.emit(member))
                .collect::<Result<Vec<_>, _>>()?;
            match (schemas.len(), has_null) {
                (0, _) => Ok(json!({ "type": "null" })),
                (1, true) => Ok(with_null(schemas.remove(0))),
                (1, false) => Ok(schemas.remove(0)),
                (_, has_null) => {
                    if has_null {
                        schemas.push(json!({ "type": "null" }));
                    }
                    Ok(json!({ "anyOf": schemas }))
                }
            }
        }

        fn reference(&mut self, id: &DefId) -> Result<Value, String> {
            self.referenced.insert(id.clone());
            let key = self.definition_key(id);
            if !self.definitions.contains_key(&key) && !self.building.contains(id) {
                self.building.insert(id.clone());
                let shaping = std::mem::take(&mut self.shaping);
                let definition = self.definition(id);
                self.shaping = shaping;
                let definition = definition?;
                self.building.remove(id);
                self.definitions.insert(key.clone(), definition);
            }
            Ok(json!({ "$ref": format!("#/$defs/{}", json_pointer_escape(&key)) }))
        }

        fn definition_key(&mut self, id: &DefId) -> String {
            if let Some(key) = self.keys.get(id) {
                return key.clone();
            }
            let name = match id {
                DefId::Class(head) | DefId::Alias(head) => head.display_name().to_string(),
                DefId::Shaped(ty) => ty.to_string(),
            };
            let taken = |candidate: &str| self.keys.values().any(|key| key == candidate);
            let mut key = name.clone();
            let mut n = 2;
            while taken(&key) {
                key = format!("{name}_{n}");
                n += 1;
            }
            self.keys.insert(id.clone(), key.clone());
            key
        }

        fn definition(&mut self, id: &DefId) -> Result<Value, String> {
            match id {
                DefId::Shaped(ty) => Err(format!(
                    "json_schema: `{ty}` is written as its shape, never by reference"
                )),
                DefId::Class(head) => self.class_object(head),
                DefId::Alias(head) => {
                    let target = find_type_alias_definition(self.ctx, head).ok_or_else(|| {
                        format!("json_schema: unknown type alias `{}`", head.display_name())
                    })?;
                    self.emit(target)
                }
            }
        }

        fn class_object(&mut self, head: &::sys_types::DefKey) -> Result<Value, String> {
            let class_def = find_class_definition(self.ctx, head)
                .ok_or_else(|| format!("json_schema: unknown class `{}`", head.display_name()))?;

            let sys_types::ClassDefinitionBody::Fields(class_fields) = &class_def.body else {
                return Err(format!(
                    "json_schema: `{}` has no JSON form",
                    head.display_name()
                ));
            };
            let naming = self.naming;
            let fallback = class_fields.iter().any(|field| field.json_fallback);
            let flatten = class_fields.iter().any(|field| field.json_flatten);
            let mut properties = serde_json::Map::new();
            let mut required = Vec::new();
            for field in class_fields.iter().filter(|field| {
                naming.shows(field.skip) && !field.json_flatten && !field.json_fallback
            }) {
                let key = naming.key(
                    &field.name,
                    field.alias.as_deref(),
                    field.json_rename.as_deref(),
                );
                let mut property = self.emit(&field.field_type)?;
                if fallback && let Some(tag) = property.as_object_mut() {
                    let kind = tag.remove("const").map(|value| match value {
                        Value::Bool(_) => "boolean",
                        Value::Number(_) => "number",
                        _ => "string",
                    });
                    if let Some(kind) = kind {
                        tag.insert("type".to_string(), json!(kind));
                    }
                }
                describe(
                    &mut property,
                    documentation(field.description.as_deref(), field.docstring.as_deref()),
                );
                properties.insert(key.to_string(), property);
                if !may_be_absent(&field.field_type, self.ctx) {
                    required.push(json!(key));
                }
            }

            let mut object = json!({
                "type": "object",
                "properties": properties,
                "required": required,
            });
            if flatten || fallback {
                object["additionalProperties"] = json!(true);
            }
            describe(
                &mut object,
                documentation(
                    class_def.description.as_deref(),
                    class_def.docstring.as_deref(),
                ),
            );
            Ok(object)
        }
    }

    fn with_null(base: Value) -> Value {
        if let Value::Object(mut object) = base {
            if !object.contains_key("const")
                && let Some(Value::String(kind)) = object.get("type")
            {
                let widened = json!([kind, "null"]);
                object.insert("type".to_string(), widened);
                if let Some(Value::Array(values)) = object.get_mut("enum") {
                    values.push(Value::Null);
                }
                return Value::Object(object);
            }
            return json!({ "anyOf": [Value::Object(object), { "type": "null" }] });
        }
        json!({ "anyOf": [base, { "type": "null" }] })
    }

    fn documentation(description: Option<&str>, docstring: Option<&str>) -> Option<String> {
        let docs = [description, docstring]
            .into_iter()
            .flatten()
            .map(str::trim)
            .filter(|docs| !docs.is_empty())
            .collect::<Vec<_>>()
            .join("\n");
        (!docs.is_empty()).then_some(docs)
    }

    fn enum_documentation(
        enum_def: &sys_types::EnumDefinition,
        naming: JsonNaming,
    ) -> Option<String> {
        let variants = shown_variants(enum_def, naming)
            .filter_map(|(key, variant)| {
                let docs = variant.rendered_description()?;
                Some(format!("- {key}: {docs}"))
            })
            .collect::<Vec<_>>()
            .join("\n");
        let sections = [
            documentation(
                enum_def.description.as_deref(),
                enum_def.docstring.as_deref(),
            ),
            (!variants.is_empty()).then_some(variants),
        ];
        let text = sections
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join("\n\n");
        (!text.is_empty()).then_some(text)
    }

    fn describe(schema: &mut Value, documentation: Option<String>) {
        let (Some(documentation), Value::Object(object)) = (documentation, schema) else {
            return;
        };
        let description = match object.get("description").and_then(Value::as_str) {
            Some(existing) => format!("{documentation}\n\n{existing}"),
            None => documentation,
        };
        object.insert("description".to_string(), Value::String(description));
    }

    fn json_pointer_escape(value: &str) -> String {
        value.replace('~', "~0").replace('/', "~1")
    }

    fn find_class_definition<'a>(
        ctx: &'a SysOpContext,
        head: &::sys_types::DefKey,
    ) -> Option<&'a sys_types::ClassDefinition> {
        ctx.class_definitions.get(head)
    }

    fn class_media(ctx: &SysOpContext, head: &::sys_types::DefKey) -> Option<baml_type::MediaKind> {
        find_class_definition(ctx, head)?.media
    }

    fn find_enum_definition<'a>(
        ctx: &'a SysOpContext,
        head: &::sys_types::DefKey,
    ) -> Option<&'a sys_types::EnumDefinition> {
        ctx.enum_definitions.get(head)
    }

    fn find_type_alias_definition<'a>(
        ctx: &'a SysOpContext,
        head: &::sys_types::DefKey,
    ) -> Option<&'a SapTy> {
        ctx.type_alias_definitions.get(head)
    }

    #[cfg(test)]
    mod tests {
        use std::sync::Arc;

        use baml_type::TypeName;
        use serde_json::json;
        use sys_types::{
            ClassDefinition, ClassFieldDefinition, DefKey, EnumDefinition, EnumVariantDefinition,
            JsonNaming, SapTy as RuntimeTy, SysOpContext,
        };

        use super::json_schema;

        fn type_name(name: &str) -> TypeName {
            TypeName::from_dotted_path(name)
        }

        fn class_ty(name: &TypeName) -> RuntimeTy {
            RuntimeTy::Class(key(name), Box::new([]))
        }

        fn tag_for(name: &TypeName) -> baml_type::typetag::TypeTag {
            use std::hash::{Hash, Hasher};
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            name.render_dotted(false).hash(&mut hasher);
            baml_type::typetag::TypeTag::of_static_index(
                (hasher.finish() & ((1 << 40) - 1)) as usize,
            )
        }

        fn key(name: &TypeName) -> DefKey {
            DefKey::new(
                tag_for(name),
                baml_type::DeclarationName::Declared(name.clone()),
            )
        }

        fn alias_ty(name: &TypeName) -> RuntimeTy {
            RuntimeTy::TypeAlias(key(name))
        }

        fn field(name: &str, field_type: RuntimeTy) -> ClassFieldDefinition {
            ClassFieldDefinition {
                name: name.to_string(),
                field_type,
                field_template: None,
                description: None,
                docstring: None,
                alias: None,
                skip: false,
                json_rename: None,
                json_flatten: false,
                json_fallback: false,
                stream_done: false,
                must_exist: false,
            }
        }

        fn class_definition(name: &TypeName, fields: Vec<ClassFieldDefinition>) -> ClassDefinition {
            ClassDefinition {
                name: name.display_name().to_string(),
                description: None,
                docstring: None,
                alias: None,
                body: sys_types::ClassDefinitionBody::Fields(fields),
                stream_done: false,
                media: None,
            }
        }

        #[test]
        fn self_referential_class_uses_defs_ref() {
            let node = type_name("pkg.Node");
            let mut classes = indexmap::IndexMap::new();
            classes.insert(
                key(&node),
                class_definition(
                    &node,
                    vec![field("next", RuntimeTy::optional(class_ty(&node)))],
                ),
            );
            let mut ctx = SysOpContext::empty();
            ctx.class_definitions = Arc::new(classes);

            let schema = json_schema(&class_ty(&node), &ctx, JsonNaming::Aliased)
                .expect("schema should lower");
            assert_eq!(schema["type"], "object");
            assert_eq!(
                schema["properties"]["next"]["anyOf"][0]["$ref"],
                "#/$defs/pkg.Node"
            );
            assert_eq!(schema["$defs"]["pkg.Node"]["type"], "object");
        }

        #[test]
        fn mutually_recursive_classes_share_defs() {
            let a = type_name("pkg.A");
            let b = type_name("pkg.B");
            let mut classes = indexmap::IndexMap::new();
            classes.insert(
                key(&a),
                class_definition(&a, vec![field("b", class_ty(&b))]),
            );
            classes.insert(
                key(&b),
                class_definition(&b, vec![field("a", RuntimeTy::optional(class_ty(&a)))]),
            );
            let mut ctx = SysOpContext::empty();
            ctx.class_definitions = Arc::new(classes);

            let schema =
                json_schema(&class_ty(&a), &ctx, JsonNaming::Aliased).expect("schema should lower");
            assert_eq!(schema["properties"]["b"]["$ref"], "#/$defs/pkg.B");
            assert_eq!(
                schema["$defs"]["pkg.B"]["properties"]["a"]["anyOf"][0]["$ref"],
                "#/$defs/pkg.A"
            );
            assert_eq!(schema["$defs"]["pkg.A"]["type"], "object");
        }

        #[test]
        fn nullable_union_widens_primitive_type() {
            let schema = json_schema(
                &RuntimeTy::optional(RuntimeTy::string()),
                &SysOpContext::empty(),
                JsonNaming::Aliased,
            )
            .expect("schema should lower");
            assert_eq!(schema, json!({ "type": ["string", "null"] }));
        }

        #[test]
        fn tuple_is_a_fixed_length_array() {
            let schema = json_schema(
                &RuntimeTy::Tuple(Box::new([RuntimeTy::int(), RuntimeTy::string()])),
                &SysOpContext::empty(),
                JsonNaming::Aliased,
            )
            .expect("schema should lower");
            assert_eq!(
                schema,
                json!({
                    "type": "array",
                    "prefixItems": [
                        {
                            "type": "integer",
                            "minimum": baml_type::int::MIN,
                            "maximum": baml_type::int::MAX,
                        },
                        { "type": "string" },
                    ],
                    "items": false,
                    "minItems": 2,
                    "maxItems": 2,
                })
            );
        }

        #[test]
        fn tuple_elements_reference_classes_and_nest() {
            let point = type_name("pkg.Point");
            let mut classes = indexmap::IndexMap::new();
            classes.insert(
                key(&point),
                class_definition(&point, vec![field("x", RuntimeTy::int())]),
            );
            let mut ctx = SysOpContext::empty();
            ctx.class_definitions = Arc::new(classes);

            let target = RuntimeTy::list(RuntimeTy::Tuple(Box::new([
                class_ty(&point),
                RuntimeTy::optional(RuntimeTy::Tuple(Box::new([RuntimeTy::bool()]))),
            ])));
            let schema =
                json_schema(&target, &ctx, JsonNaming::Aliased).expect("schema should lower");
            let tuple = &schema["items"];
            assert_eq!(tuple["minItems"], 2);
            assert_eq!(tuple["maxItems"], 2);
            assert_eq!(tuple["items"], false);
            assert_eq!(tuple["prefixItems"][0]["$ref"], "#/$defs/pkg.Point");
            assert_eq!(
                tuple["prefixItems"][1],
                json!({
                    "type": ["array", "null"],
                    "prefixItems": [{ "type": "boolean" }],
                    "items": false,
                    "minItems": 1,
                    "maxItems": 1,
                })
            );
            assert_eq!(schema["$defs"]["pkg.Point"]["type"], "object");
        }

        #[test]
        fn class_refs_escape_json_pointer_tokens() {
            let holder = type_name("pkg.Holder");
            let escaped = type_name("pkg.A/B~C");
            let mut classes = indexmap::IndexMap::new();
            classes.insert(
                key(&holder),
                class_definition(&holder, vec![field("value", class_ty(&escaped))]),
            );
            classes.insert(
                key(&escaped),
                class_definition(&escaped, vec![field("value", RuntimeTy::int())]),
            );
            let mut ctx = SysOpContext::empty();
            ctx.class_definitions = Arc::new(classes);

            let schema = json_schema(&class_ty(&holder), &ctx, JsonNaming::Aliased)
                .expect("schema should lower");
            assert_eq!(schema["properties"]["value"]["$ref"], "#/$defs/pkg.A~1B~0C");
            assert_eq!(schema["$defs"]["pkg.A/B~C"]["type"], "object");
        }

        #[test]
        fn enum_variant_aliases_become_schema_values() {
            let status = type_name("pkg.Status");
            let mut enums = indexmap::IndexMap::new();
            enums.insert(
                key(&status),
                EnumDefinition {
                    name: "Status".to_string(),
                    description: None,
                    docstring: None,
                    alias: None,
                    declared_variants: vec![
                        EnumVariantDefinition {
                            name: "Ready".to_string(),
                            description: None,
                            docstring: None,
                            alias: Some("ready-now".to_string()),
                            skip: false,
                            json_rename: None,
                        },
                        EnumVariantDefinition {
                            name: "Done".to_string(),
                            description: None,
                            docstring: None,
                            alias: None,
                            skip: false,
                            json_rename: None,
                        },
                    ],
                },
            );
            let mut ctx = SysOpContext::empty();
            ctx.enum_definitions = Arc::new(enums);

            let schema = json_schema(&RuntimeTy::Enum(key(&status)), &ctx, JsonNaming::Aliased)
                .expect("schema should lower");
            assert_eq!(
                schema,
                json!({ "type": "string", "enum": ["ready-now", "Done"] })
            );
        }

        fn documented(mut field: ClassFieldDefinition, description: &str) -> ClassFieldDefinition {
            field.description = Some(description.to_string());
            field
        }

        fn variant(name: &str, description: Option<&str>) -> EnumVariantDefinition {
            EnumVariantDefinition {
                name: name.to_string(),
                description: description.map(str::to_string),
                docstring: None,
                alias: None,
                skip: false,
                json_rename: None,
            }
        }

        fn gym_type_enum() -> EnumDefinition {
            EnumDefinition {
                name: "GymType".to_string(),
                description: Some("The kind of place the user trains in.".to_string()),
                docstring: None,
                alias: None,
                declared_variants: vec![
                    variant("COMMERCIAL", Some("Commercial gym")),
                    EnumVariantDefinition {
                        docstring: Some("A gym at home.".to_string()),
                        alias: Some("garage".to_string()),
                        ..variant("GARAGE", Some("Garage gym"))
                    },
                    variant("CUSTOM", None),
                ],
            }
        }

        #[test]
        fn class_and_field_descriptions_reach_the_schema() {
            let gym = type_name("pkg.Gym");
            let owner = type_name("pkg.Owner");
            let mut classes = indexmap::IndexMap::new();
            classes.insert(
                key(&gym),
                ClassDefinition {
                    description: Some("A gym to save for the user.".to_string()),
                    docstring: Some("Saved per user.".to_string()),
                    ..class_definition(
                        &gym,
                        vec![
                            ClassFieldDefinition {
                                docstring: Some("Shown on the card.".to_string()),
                                ..documented(field("name", RuntimeTy::string()), "Short gym name.")
                            },
                            documented(field("owner", class_ty(&owner)), "Who owns it."),
                            field("capacity", RuntimeTy::int()),
                        ],
                    )
                },
            );
            classes.insert(
                key(&owner),
                ClassDefinition {
                    description: Some("A HYBRD user.".to_string()),
                    ..class_definition(&owner, vec![field("id", RuntimeTy::string())])
                },
            );
            let mut ctx = SysOpContext::empty();
            ctx.class_definitions = Arc::new(classes);

            let schema = json_schema(&class_ty(&gym), &ctx, JsonNaming::Aliased)
                .expect("schema should lower");
            assert_eq!(
                schema["description"],
                "A gym to save for the user.\nSaved per user."
            );
            assert_eq!(
                schema["properties"]["name"],
                json!({ "type": "string", "description": "Short gym name.\nShown on the card." })
            );
            assert_eq!(
                schema["properties"]["owner"],
                json!({ "$ref": "#/$defs/pkg.Owner", "description": "Who owns it." })
            );
            assert_eq!(
                schema["properties"]["capacity"],
                json!({
                    "type": "integer",
                    "minimum": baml_type::int::MIN,
                    "maximum": baml_type::int::MAX,
                })
            );
            assert_eq!(schema["$defs"]["pkg.Owner"]["description"], "A HYBRD user.");
        }

        #[test]
        fn blank_descriptions_add_nothing() {
            let gym = type_name("pkg.Gym");
            let mut classes = indexmap::IndexMap::new();
            classes.insert(
                key(&gym),
                ClassDefinition {
                    description: Some("  ".to_string()),
                    ..class_definition(
                        &gym,
                        vec![documented(field("name", RuntimeTy::string()), "\n")],
                    )
                },
            );
            let mut ctx = SysOpContext::empty();
            ctx.class_definitions = Arc::new(classes);

            let schema = json_schema(&class_ty(&gym), &ctx, JsonNaming::Aliased)
                .expect("schema should lower");
            assert_eq!(
                schema,
                json!({
                    "type": "object",
                    "properties": { "name": { "type": "string" } },
                    "required": ["name"],
                })
            );
        }

        #[test]
        fn enum_descriptions_document_the_variants() {
            let gym_type = type_name("pkg.GymType");
            let mut enums = indexmap::IndexMap::new();
            enums.insert(key(&gym_type), gym_type_enum());
            let mut ctx = SysOpContext::empty();
            ctx.enum_definitions = Arc::new(enums);

            let schema = json_schema(&RuntimeTy::Enum(key(&gym_type)), &ctx, JsonNaming::Aliased)
                .expect("schema should lower");
            assert_eq!(
                schema,
                json!({
                    "type": "string",
                    "enum": ["COMMERCIAL", "garage", "CUSTOM"],
                    "description": "The kind of place the user trains in.\n\n- COMMERCIAL: Commercial gym\n- garage: Garage gym A gym at home.",
                })
            );
        }

        #[test]
        fn a_field_description_precedes_its_enum_documentation() {
            let gym = type_name("pkg.Gym");
            let gym_type = type_name("pkg.GymType");
            let mut classes = indexmap::IndexMap::new();
            classes.insert(
                key(&gym),
                class_definition(
                    &gym,
                    vec![documented(
                        field(
                            "gym_type",
                            RuntimeTy::optional(RuntimeTy::Enum(key(&gym_type))),
                        ),
                        "Where the user trains.",
                    )],
                ),
            );
            let mut enums = indexmap::IndexMap::new();
            enums.insert(
                key(&gym_type),
                EnumDefinition {
                    description: None,
                    ..gym_type_enum()
                },
            );
            let mut ctx = SysOpContext::empty();
            ctx.class_definitions = Arc::new(classes);
            ctx.enum_definitions = Arc::new(enums);

            let schema = json_schema(&class_ty(&gym), &ctx, JsonNaming::Aliased)
                .expect("schema should lower");
            assert_eq!(
                schema["properties"]["gym_type"],
                json!({
                    "type": ["string", "null"],
                    "enum": ["COMMERCIAL", "garage", "CUSTOM", null],
                    "description": "Where the user trains.\n\n- COMMERCIAL: Commercial gym\n- garage: Garage gym A gym at home.",
                })
            );
        }

        #[test]
        fn nullable_enum_and_literal_accept_null() {
            let gym_type = type_name("pkg.GymType");
            let mut enums = indexmap::IndexMap::new();
            enums.insert(key(&gym_type), gym_type_enum());
            let mut ctx = SysOpContext::empty();
            ctx.enum_definitions = Arc::new(enums);

            let nullable_enum = json_schema(
                &RuntimeTy::optional(RuntimeTy::Enum(key(&gym_type))),
                &ctx,
                JsonNaming::Aliased,
            )
            .expect("schema should lower");
            assert_eq!(nullable_enum["type"], json!(["string", "null"]));
            assert_eq!(
                nullable_enum["enum"],
                json!(["COMMERCIAL", "garage", "CUSTOM", null])
            );

            let literal = RuntimeTy::Literal(
                baml_type::Literal::String("auto".to_string()),
                baml_type::Freshness::Regular,
            );
            let nullable_literal =
                json_schema(&RuntimeTy::optional(literal), &ctx, JsonNaming::Aliased)
                    .expect("schema should lower");
            assert_eq!(
                nullable_literal,
                json!({ "anyOf": [{ "type": "string", "const": "auto" }, { "type": "null" }] })
            );
        }

        #[test]
        fn recursive_json_alias_uses_a_self_ref() {
            let json_name = type_name(baml_base::qualified_name::BAML_JSON_JSON);
            let json_alias = alias_ty(&json_name);
            let target = RuntimeTy::union([
                RuntimeTy::null(),
                RuntimeTy::bool(),
                RuntimeTy::int(),
                RuntimeTy::float(),
                RuntimeTy::string(),
                RuntimeTy::list(json_alias.clone()),
                RuntimeTy::map(RuntimeTy::string(), json_alias.clone()),
            ]);
            let mut aliases = indexmap::IndexMap::new();
            aliases.insert(key(&json_name), target);
            let mut ctx = SysOpContext::empty();
            ctx.type_alias_definitions = Arc::new(aliases);

            let schema =
                json_schema(&json_alias, &ctx, JsonNaming::Aliased).expect("schema should lower");
            assert_eq!(schema["$ref"], "#/$defs/baml.json.json");
            let definition = &schema["$defs"]["baml.json.json"];
            assert_eq!(
                definition["anyOf"][4]["items"]["$ref"],
                "#/$defs/baml.json.json"
            );
            assert_eq!(
                definition["anyOf"][5]["additionalProperties"]["$ref"],
                "#/$defs/baml.json.json"
            );
        }
    }
}

impl<T> io::IoNamespaceAi for T {}

pub fn render_output_format_op(
    return_type: &::sys_types::SapTy,
    ctx: &SysOpContext,
) -> SysOpOutput<String> {
    SysOpOutput::ok(crate::output_format::render_output_format(return_type, ctx))
}

pub fn reaches_media_op(t: &::sys_types::SapTy, ctx: &SysOpContext) -> SysOpOutput<bool> {
    match schema::reaches_media(t, ctx) {
        Ok(reaches) => SysOpOutput::ok(reaches),
        Err(message) => SysOpOutput::err(VmBamlError::Unsupported { message }),
    }
}

pub fn build_output_format_op(
    return_type: &::sys_types::SapTy,
    ctx: &SysOpContext,
) -> SysOpOutput<io::owned::ai::OutputFormat> {
    let content = crate::output_format::build_output_format_content(return_type, ctx);
    SysOpOutput::ok(std::sync::Arc::new(content))
}

pub fn get_return_type_op(
    function_name: &str,
    ctx: &SysOpContext,
) -> SysOpOutput<::sys_types::SapTy> {
    let outcome = lookup_llm_function(function_name, &ctx.llm_functions);
    let sys_types::ResolveOutcome::Found(_, info) = outcome else {
        return SysOpOutput::err(llm_function_lookup_error(function_name, &outcome));
    };
    SysOpOutput::ok(info.return_type.clone())
}

struct DefaultIoOps;

impl io::IoClassReflectPackage for DefaultIoOps {
    fn _compile(
        &self,
        _heap: &Arc<BexHeap>,
        _call_id: CallId,
        _files: indexmap::IndexMap<String, String>,
        _packages: indexmap::IndexMap<String, io::owned::reflect::Package>,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<io::owned::reflect::CompileArtifact> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "runtime-compiler".to_string(),
            message: "runtime compiler is not installed".to_string(),
        })
    }
}

impl io::IoNamespaceReflect for DefaultIoOps {}

impl io::IoNamespaceFs for DefaultIoOps {
    fn metadata(
        &self,
        _heap: &Arc<BexHeap>,
        _call_id: CallId,
        _path: String,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<io::owned::fs::Metadata> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "fs".into(),
            message: "Operation not supported on this platform".into(),
        })
    }
    fn rename(
        &self,
        _heap: &Arc<BexHeap>,
        _call_id: CallId,
        _source: String,
        _destination: String,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<()> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "fs".into(),
            message: "Operation not supported on this platform".into(),
        })
    }
    fn canonicalize(
        &self,
        _heap: &Arc<BexHeap>,
        _call_id: CallId,
        _path: String,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<String> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "fs".into(),
            message: "Operation not supported on this platform".into(),
        })
    }
    fn write_atomic(
        &self,
        _heap: &Arc<BexHeap>,
        _call_id: CallId,
        _path: String,
        _content: Vec<u8>,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<()> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "fs".into(),
            message: "Operation not supported on this platform".into(),
        })
    }
    fn make_temp_dir(
        &self,
        _heap: &Arc<BexHeap>,
        _call_id: CallId,
        _prefix: String,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<String> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "fs".into(),
            message: "Operation not supported on this platform".into(),
        })
    }
    fn lock(
        &self,
        _heap: &Arc<BexHeap>,
        _call_id: CallId,
        _path: String,
        _timeout_ms: i64,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<io::owned::fs::Lock> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "fs".into(),
            message: "Operation not supported on this platform".into(),
        })
    }
    fn open(
        &self,
        _h: &Arc<BexHeap>,
        _c: CallId,
        _path: String,
        _mode: BexExternalValue,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<io::owned::fs::File> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "filesystem".to_string(),
            message: "Operation not supported on this platform".to_string(),
        })
    }

    fn exists(
        &self,
        _h: &Arc<BexHeap>,
        _c: CallId,
        _path: String,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<bool> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "filesystem".to_string(),
            message: "Operation not supported on this platform".to_string(),
        })
    }

    fn remove(
        &self,
        _h: &Arc<BexHeap>,
        _c: CallId,
        _path: String,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<()> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "filesystem".to_string(),
            message: "Operation not supported on this platform".to_string(),
        })
    }

    fn remove_dir(
        &self,
        _h: &Arc<BexHeap>,
        _c: CallId,
        _path: String,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<()> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "filesystem".to_string(),
            message: "Operation not supported on this platform".to_string(),
        })
    }

    fn remove_dir_all(
        &self,
        _h: &Arc<BexHeap>,
        _c: CallId,
        _path: String,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<()> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "filesystem".to_string(),
            message: "Operation not supported on this platform".to_string(),
        })
    }

    fn size(
        &self,
        _h: &Arc<BexHeap>,
        _c: CallId,
        _path: String,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<i64> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "filesystem".to_string(),
            message: "Operation not supported on this platform".to_string(),
        })
    }

    fn read(
        &self,
        _h: &Arc<BexHeap>,
        _c: CallId,
        _path: String,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<String> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "filesystem".to_string(),
            message: "Operation not supported on this platform".to_string(),
        })
    }

    fn write_bytes(
        &self,
        _h: &Arc<BexHeap>,
        _c: CallId,
        _path: String,
        _content: Vec<u8>,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<i64> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "filesystem".to_string(),
            message: "Operation not supported on this platform".to_string(),
        })
    }

    fn read_dir(
        &self,
        _h: &Arc<BexHeap>,
        _c: CallId,
        _path: String,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<Vec<io::owned::fs::DirEntry>> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "filesystem".to_string(),
            message: "Operation not supported on this platform".to_string(),
        })
    }

    fn mkdir(
        &self,
        _h: &Arc<BexHeap>,
        _c: CallId,
        _path: String,
        _options: io::owned::fs::MkdirOptions,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<()> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "filesystem".to_string(),
            message: "Operation not supported on this platform".to_string(),
        })
    }

    fn chmod(
        &self,
        _h: &Arc<BexHeap>,
        _c: CallId,
        _path: String,
        _mode: i64,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<()> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "filesystem".to_string(),
            message: "File permissions are not supported on this platform".to_string(),
        })
    }

    fn symlink(
        &self,
        _h: &Arc<BexHeap>,
        _c: CallId,
        _target: String,
        _path: String,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<()> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "filesystem".to_string(),
            message: "Symbolic links are not supported on this platform".to_string(),
        })
    }
}

impl io::IoClassHttpResponse for DefaultIoOps {
    fn new(
        &self,
        _h: &Arc<BexHeap>,
        _c: CallId,
        _status_code: i64,
        _headers: indexmap::IndexMap<String, String>,
        _body: Vec<u8>,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<io::owned::http::Response> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "http".to_string(),
            message: "Operation not supported on this platform".to_string(),
        })
    }
    fn new_streaming(
        &self,
        _h: &Arc<BexHeap>,
        _c: CallId,
        _status_code: i64,
        _headers: indexmap::IndexMap<String, String>,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<io::owned::http::Response> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "http".to_string(),
            message: "Operation not supported on this platform".to_string(),
        })
    }
}

impl io::IoClassHttpTlsConfig for DefaultIoOps {
    fn _new(
        &self,
        _h: &Arc<BexHeap>,
        _c: CallId,
        _cert_pem: Vec<u8>,
        _key_pem: Vec<u8>,
        _allow_tls1_2: bool,
        _handshake_timeout_nanos: Arc<num_bigint::BigInt>,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<io::owned::http::TlsConfig> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "http".to_string(),
            message: "Operation not supported on this platform".to_string(),
        })
    }
}

impl io::IoClassHttpServer for DefaultIoOps {
    fn bind(
        &self,
        _h: &Arc<BexHeap>,
        _c: CallId,
        _addr: String,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<io::owned::http::Server> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "http".to_string(),
            message: "Operation not supported on this platform".to_string(),
        })
    }

    fn _serve(
        &self,
        _h: &Arc<BexHeap>,
        _c: CallId,
        _state: io::owned::http::ServerState,
        _handler: bex_external_types::Handle,
        _websocket: bex_external_types::Handle,
        _run_websocket: bex_external_types::Handle,
        _tls_keys: Option<io::owned::http::TlsKeys>,
        _allow_tls1_2: bool,
        _tls_handshake_timeout_nanos: Arc<num_bigint::BigInt>,
        _allow_http1: bool,
        _allow_http2: bool,
        _max_body_size: i64,
        _max_connections: i64,
        _header_read_timeout_nanos: Arc<num_bigint::BigInt>,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<()> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "http".to_string(),
            message: "Operation not supported on this platform".to_string(),
        })
    }
}

impl io::IoNamespaceHttp for DefaultIoOps {
    fn _fetch(
        &self,
        _h: &Arc<BexHeap>,
        _c: CallId,
        _url: String,
        _timeout_nanos: Arc<num_bigint::BigInt>,
        _connect_timeout_nanos: Arc<num_bigint::BigInt>,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<io::owned::http::Response> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "http".to_string(),
            message: "Operation not supported on this platform".to_string(),
        })
    }
    fn _send(
        &self,
        _h: &Arc<BexHeap>,
        _c: CallId,
        _req: io::owned::http::Request,
        _timeout_nanos: Arc<num_bigint::BigInt>,
        _connect_timeout_nanos: Arc<num_bigint::BigInt>,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<io::owned::http::Response> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "http".to_string(),
            message: "Operation not supported on this platform".to_string(),
        })
    }
    fn _send_sse(
        &self,
        _h: &Arc<BexHeap>,
        _c: CallId,
        _req: io::owned::http::Request,
        _timeout_nanos: Arc<num_bigint::BigInt>,
        _connect_timeout_nanos: Arc<num_bigint::BigInt>,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<io::owned::http::SseStream> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "http".to_string(),
            message: "Operation not supported on this platform".to_string(),
        })
    }
}

impl io::IoNamespaceWs for DefaultIoOps {
    fn _connect(
        &self,
        _h: &Arc<BexHeap>,
        _c: CallId,
        _url: String,
        _headers: indexmap::IndexMap<String, String>,
        _timeout_nanos: Arc<num_bigint::BigInt>,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<io::owned::ws::WebSocket> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "websocket".to_string(),
            message: "Operation not supported on this platform".to_string(),
        })
    }
    fn _accept_upgraded(
        &self,
        _h: &Arc<BexHeap>,
        _c: CallId,
        _conn: BexExternalValue,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<io::owned::ws::WebSocket> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "websocket".to_string(),
            message: "Operation not supported on this platform".to_string(),
        })
    }
}

impl io::IoClassNetTcpStream for DefaultIoOps {
    fn _connect(
        &self,
        _h: &Arc<BexHeap>,
        _c: CallId,
        _addr: String,
        _timeout_nanos: Arc<num_bigint::BigInt>,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<io::owned::net::TcpStream> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "network".to_string(),
            message: "Operation not supported on this platform".to_string(),
        })
    }
}

impl io::IoClassNetTcpListener for DefaultIoOps {
    fn bind(
        &self,
        _h: &Arc<BexHeap>,
        _c: CallId,
        _addr: String,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<io::owned::net::TcpListener> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "network".to_string(),
            message: "Operation not supported on this platform".to_string(),
        })
    }
}

impl io::IoClassNetUdpSocket for DefaultIoOps {
    fn bind(
        &self,
        _h: &Arc<BexHeap>,
        _c: CallId,
        _addr: String,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<io::owned::net::UdpSocket> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "network".to_string(),
            message: "Operation not supported on this platform".to_string(),
        })
    }
}

impl io::IoNamespaceNet for DefaultIoOps {}

impl io::IoNamespaceEnv for DefaultIoOps {
    fn get(
        &self,
        _h: &Arc<BexHeap>,
        _c: CallId,
        _key: String,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<Option<String>> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "environment".to_string(),
            message: "Operation not supported on this platform".to_string(),
        })
    }
}

impl io::IoNamespaceIo for DefaultIoOps {
    fn input(
        &self,
        _h: &Arc<BexHeap>,
        _c: CallId,
        _prompt: Option<String>,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<String> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "stdio".to_string(),
            message: "Operation not supported on this platform".to_string(),
        })
    }
    fn print(
        &self,
        _h: &Arc<BexHeap>,
        _c: CallId,
        _s: String,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<()> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "stdio".to_string(),
            message: "Operation not supported on this platform".to_string(),
        })
    }
    fn eprint(
        &self,
        _h: &Arc<BexHeap>,
        _c: CallId,
        _s: String,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<()> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "stdio".to_string(),
            message: "Operation not supported on this platform".to_string(),
        })
    }
}

impl io::IoNamespaceSys for DefaultIoOps {
    fn host_info(
        &self,
        _: &Arc<BexHeap>,
        _: CallId,
        _: &SysOpContext,
    ) -> SysOpOutput<io::owned::sys::HostInfo> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "host information".into(),
            message: "Operation not supported on this platform".into(),
        })
    }

    fn current_dir(
        &self,
        _heap: &Arc<BexHeap>,
        _call_id: CallId,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<String> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "sys".into(),
            message: "Operation not supported on this platform".into(),
        })
    }
    fn current_exe(
        &self,
        _heap: &Arc<BexHeap>,
        _call_id: CallId,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<String> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "sys".into(),
            message: "Operation not supported on this platform".into(),
        })
    }
    fn home_dir(
        &self,
        _heap: &Arc<BexHeap>,
        _call_id: CallId,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<Option<String>> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "sys".into(),
            message: "Operation not supported on this platform".into(),
        })
    }
    fn platform(
        &self,
        _heap: &Arc<BexHeap>,
        _call_id: CallId,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<String> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "sys".into(),
            message: "Operation not supported on this platform".into(),
        })
    }
    fn host_target(
        &self,
        _heap: &Arc<BexHeap>,
        _call_id: CallId,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<String> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "sys".into(),
            message: "Operation not supported on this platform".into(),
        })
    }
    fn collect_garbage(
        &self,
        _h: &Arc<BexHeap>,
        _c: CallId,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<()> {
        SysOpOutput::ok(())
    }

    fn _run(
        &self,
        _h: &Arc<BexHeap>,
        _c: CallId,
        _program: String,
        _args: Vec<String>,
        _options: io::owned::sys::ProcessOptions,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<io::owned::sys::ProcessOutput> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "process".to_string(),
            message: "Operation not supported on this platform".to_string(),
        })
    }

    fn _subprocess(
        &self,
        _h: &Arc<BexHeap>,
        _c: CallId,
        _program: String,
        _args: Vec<String>,
        _options: io::owned::sys::ProcessOptions,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<io::owned::sys::Subprocess> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "process".to_string(),
            message: "Operation not supported on this platform".to_string(),
        })
    }

    fn _shell(
        &self,
        _h: &Arc<BexHeap>,
        _c: CallId,
        _command: String,
        _options: io::owned::sys::ProcessOptions,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<io::owned::sys::ProcessOutput> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "process".to_string(),
            message: "Operation not supported on this platform".to_string(),
        })
    }

    fn _sleep(
        &self,
        _h: &Arc<BexHeap>,
        _c: CallId,
        _delay_nanos: Arc<num_bigint::BigInt>,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<()> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "timer".to_string(),
            message: "Operation not supported on this platform".to_string(),
        })
    }

    fn pid(&self, _h: &Arc<BexHeap>, _c: CallId, _ctx: &SysOpContext) -> SysOpOutput<i64> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "process-id".to_string(),
            message: "Operation not supported on this platform".to_string(),
        })
    }
}

impl io::IoNamespaceGlob for DefaultIoOps {
    fn new(
        &self,
        _h: &Arc<BexHeap>,
        _c: CallId,
        _pattern: String,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<io::owned::glob::Glob> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "filesystem".to_string(),
            message: "Operation not supported on this platform".to_string(),
        })
    }
}

impl io::IoNamespaceHost for DefaultIoOps {
    fn _call_host_value(
        &self,
        _heap: &Arc<BexHeap>,
        _call_id: CallId,
        _handle: BexExternalValue,
        _args: Vec<BexExternalValue>,
        _type_arg_0: ::sys_types::SapTy,
        _type_arg_1: ::sys_types::SapTy,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<BexExternalValue> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "host-callable".to_string(),
            message: "Operation not supported on this platform".to_string(),
        })
    }
}

impl io::IoClassTimeInstant for DefaultIoOps {
    fn now(
        &self,
        _h: &Arc<BexHeap>,
        _c: CallId,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<io::owned::time::Instant> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "clock".to_string(),
            message: "Operation not supported on this platform".to_string(),
        })
    }
}

impl io::IoNamespaceTime for DefaultIoOps {
    fn system_timezone(
        &self,
        _h: &Arc<BexHeap>,
        _c: CallId,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<String> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "timezone-database".to_string(),
            message: "Operation not supported on this platform".to_string(),
        })
    }

    fn _tz_offset_at(
        &self,
        _h: &Arc<BexHeap>,
        _c: CallId,
        _timezone: String,
        _at_ns: Arc<num_bigint::BigInt>,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<Option<i64>> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "timezone-database".to_string(),
            message: "Operation not supported on this platform".to_string(),
        })
    }

    fn _tz_to_instant(
        &self,
        _h: &Arc<BexHeap>,
        _c: CallId,
        _timezone: String,
        _civil_ns: Arc<num_bigint::BigInt>,
        _disambiguation: String,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<Option<Arc<num_bigint::BigInt>>> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "timezone-database".to_string(),
            message: "Operation not supported on this platform".to_string(),
        })
    }
}

impl io::IoClassRandomSystemRandom for DefaultIoOps {
    fn _random(
        &self,
        _h: &Arc<BexHeap>,
        _c: CallId,
        _bytes: i64,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<Vec<u8>> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "randomness".to_string(),
            message: "Operation not supported on this platform".to_string(),
        })
    }
    fn _random_int(&self, _h: &Arc<BexHeap>, _c: CallId, _ctx: &SysOpContext) -> SysOpOutput<i64> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "randomness".to_string(),
            message: "Operation not supported on this platform".to_string(),
        })
    }
}

impl io::IoNamespaceRandom for DefaultIoOps {}

impl io::IoNamespaceAiInternal for DefaultIoOps {
    fn render_output_format(
        &self,
        _h: &Arc<BexHeap>,
        _c: CallId,
        return_type: ::sys_types::SapTy,
        ctx: &SysOpContext,
    ) -> SysOpOutput<String> {
        render_output_format_op(&return_type, ctx)
    }
    fn build_output_format(
        &self,
        _h: &Arc<BexHeap>,
        _c: CallId,
        return_type: ::sys_types::SapTy,
        ctx: &SysOpContext,
    ) -> SysOpOutput<io::owned::ai::OutputFormat> {
        build_output_format_op(&return_type, ctx)
    }
    fn reaches_media(
        &self,
        _h: &Arc<BexHeap>,
        _c: CallId,
        t: ::sys_types::SapTy,
        ctx: &SysOpContext,
    ) -> SysOpOutput<bool> {
        reaches_media_op(&t, ctx)
    }
    fn get_return_type(
        &self,
        _h: &Arc<BexHeap>,
        _c: CallId,
        function_name: String,
        ctx: &SysOpContext,
    ) -> SysOpOutput<::sys_types::SapTy> {
        get_return_type_op(&function_name, ctx)
    }
    fn _gcp_access_token(
        &self,
        _h: &Arc<BexHeap>,
        _c: CallId,
        _credentials_json: Option<String>,
        _scope: String,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<String> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "gcp-credentials".to_string(),
            message: "Operation not supported on this platform".to_string(),
        })
    }
    fn _gcp_project_id(
        &self,
        _h: &Arc<BexHeap>,
        _c: CallId,
        _credentials_json: Option<String>,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<Option<String>> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "gcp-credentials".to_string(),
            message: "Operation not supported on this platform".to_string(),
        })
    }
    fn _gcp_quota_project_id(
        &self,
        _h: &Arc<BexHeap>,
        _c: CallId,
        _credentials_json: Option<String>,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<Option<String>> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "gcp-credentials".to_string(),
            message: "Operation not supported on this platform".to_string(),
        })
    }
    fn _aws_sign_request(
        &self,
        _h: &Arc<BexHeap>,
        _c: CallId,
        _request: BexExternalValue,
        _service: String,
        _region: Option<String>,
        _profile: Option<String>,
        _access_key_id: Option<String>,
        _secret_access_key: Option<String>,
        _session_token: Option<String>,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<BexExternalValue> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "aws-credentials".to_string(),
            message: "Operation not supported on this platform".to_string(),
        })
    }
    fn _aws_resolve_region(
        &self,
        _h: &Arc<BexHeap>,
        _c: CallId,
        _region: Option<String>,
        _profile: Option<String>,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<Option<String>> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "aws-credentials".to_string(),
            message: "Operation not supported on this platform".to_string(),
        })
    }
}

impl io::IoPackageBaml for DefaultIoOps {}

pub struct IoSysOpsBuilder {
    inner: io::SysOps,
}

impl IoSysOpsBuilder {
    pub fn new() -> Self {
        Self {
            inner: io::SysOps::from_impl(DefaultIoOps),
        }
    }

    #[must_use]
    pub fn from_ops(ops: io::SysOps) -> Self {
        Self { inner: ops }
    }

    pub fn build(self) -> io::SysOps {
        self.inner
    }

    #[must_use]
    pub fn with_env_instance(
        mut self,
        instance: Arc<dyn io::IoNamespaceEnv + Send + Sync + 'static>,
    ) -> Self {
        self.inner.baml_env_get = {
            let t = instance;
            Arc::new(move |heap, permit, args, ctx, call_id| {
                t.__glue_baml_env_get(heap, permit, args, ctx, call_id)
            })
        };
        self
    }

    #[must_use]
    pub fn with_io_instance(
        mut self,
        instance: Arc<dyn io::IoNamespaceIo + Send + Sync + 'static>,
    ) -> Self {
        self.inner.baml_io_input = {
            let t = instance.clone();
            Arc::new(move |heap, permit, args, ctx, call_id| {
                t.__glue_baml_io_input(heap, permit, args, ctx, call_id)
            })
        };
        self.inner.baml_io_print = {
            let t = instance.clone();
            Arc::new(move |heap, permit, args, ctx, call_id| {
                t.__glue_baml_io_print(heap, permit, args, ctx, call_id)
            })
        };
        self.inner.baml_io_eprint = {
            let t = instance;
            Arc::new(move |heap, permit, args, ctx, call_id| {
                t.__glue_baml_io_eprint(heap, permit, args, ctx, call_id)
            })
        };
        self
    }

    #[must_use]
    pub fn with_fs_instance(
        mut self,
        instance: Arc<dyn io::IoNamespaceFs + Send + Sync + 'static>,
    ) -> Self {
        self.inner.baml_fs_metadata = {
            let t = instance.clone();
            Arc::new(move |heap, permit, args, ctx, call_id| {
                t.__glue_baml_fs_metadata(heap, permit, args, ctx, call_id)
            })
        };
        self.inner.baml_fs_rename = {
            let t = instance.clone();
            Arc::new(move |heap, permit, args, ctx, call_id| {
                t.__glue_baml_fs_rename(heap, permit, args, ctx, call_id)
            })
        };
        self.inner.baml_fs_canonicalize = {
            let t = instance.clone();
            Arc::new(move |heap, permit, args, ctx, call_id| {
                t.__glue_baml_fs_canonicalize(heap, permit, args, ctx, call_id)
            })
        };
        self.inner.baml_fs_write_atomic = {
            let t = instance.clone();
            Arc::new(move |heap, permit, args, ctx, call_id| {
                t.__glue_baml_fs_write_atomic(heap, permit, args, ctx, call_id)
            })
        };
        self.inner.baml_fs_make_temp_dir = {
            let t = instance.clone();
            Arc::new(move |heap, permit, args, ctx, call_id| {
                t.__glue_baml_fs_make_temp_dir(heap, permit, args, ctx, call_id)
            })
        };
        self.inner.baml_fs_lock = {
            let t = instance.clone();
            Arc::new(move |heap, permit, args, ctx, call_id| {
                t.__glue_baml_fs_lock(heap, permit, args, ctx, call_id)
            })
        };
        self.inner.baml_fs_open = {
            let t = instance.clone();
            Arc::new(move |heap, permit, args, ctx, call_id| {
                t.__glue_baml_fs_open(heap, permit, args, ctx, call_id)
            })
        };
        self.inner.baml_fs_exists = {
            let t = instance.clone();
            Arc::new(move |heap, permit, args, ctx, call_id| {
                t.__glue_baml_fs_exists(heap, permit, args, ctx, call_id)
            })
        };
        self.inner.baml_fs_remove = {
            let t = instance.clone();
            Arc::new(move |heap, permit, args, ctx, call_id| {
                t.__glue_baml_fs_remove(heap, permit, args, ctx, call_id)
            })
        };
        self.inner.baml_fs_size = {
            let t = instance.clone();
            Arc::new(move |heap, permit, args, ctx, call_id| {
                t.__glue_baml_fs_size(heap, permit, args, ctx, call_id)
            })
        };
        self.inner.baml_fs_read = {
            let t = instance.clone();
            Arc::new(move |heap, permit, args, ctx, call_id| {
                t.__glue_baml_fs_read(heap, permit, args, ctx, call_id)
            })
        };
        self.inner.baml_fs_write_bytes = {
            let t = instance.clone();
            Arc::new(move |heap, permit, args, ctx, call_id| {
                t.__glue_baml_fs_write_bytes(heap, permit, args, ctx, call_id)
            })
        };
        self.inner.baml_fs_read_dir = {
            let t = instance.clone();
            Arc::new(move |heap, permit, args, ctx, call_id| {
                t.__glue_baml_fs_read_dir(heap, permit, args, ctx, call_id)
            })
        };
        self.inner.baml_fs_mkdir = {
            let t = instance.clone();
            Arc::new(move |heap, permit, args, ctx, call_id| {
                t.__glue_baml_fs_mkdir(heap, permit, args, ctx, call_id)
            })
        };
        self.inner.baml_fs_chmod = {
            let t = instance.clone();
            Arc::new(move |heap, permit, args, ctx, call_id| {
                t.__glue_baml_fs_chmod(heap, permit, args, ctx, call_id)
            })
        };
        self.inner.baml_fs_symlink = {
            let t = instance;
            Arc::new(move |heap, permit, args, ctx, call_id| {
                t.__glue_baml_fs_symlink(heap, permit, args, ctx, call_id)
            })
        };
        self
    }

    #[must_use]
    pub fn with_fs_read_instance(
        mut self,
        instance: Arc<dyn io::IoNamespaceFs + Send + Sync + 'static>,
    ) -> Self {
        self.inner.baml_fs_read = {
            let t = instance;
            Arc::new(move |heap, permit, args, ctx, call_id| {
                t.__glue_baml_fs_read(heap, permit, args, ctx, call_id)
            })
        };
        self
    }

    #[must_use]
    pub fn with_glob_instance(
        mut self,
        instance: Arc<dyn io::IoNamespaceGlob + Send + Sync + 'static>,
    ) -> Self {
        self.inner.baml_glob_new = {
            let t = instance;
            Arc::new(move |heap, permit, args, ctx, call_id| {
                t.__glue_baml_glob_new(heap, permit, args, ctx, call_id)
            })
        };
        self
    }

    #[must_use]
    pub fn with_http_instance(
        mut self,
        instance: Arc<dyn io::IoNamespaceHttp + Send + Sync + 'static>,
    ) -> Self {
        self.inner.baml_http__fetch = {
            let t = instance.clone();
            Arc::new(move |heap, permit, args, ctx, call_id| {
                t.__glue_baml_http__fetch(heap, permit, args, ctx, call_id)
            })
        };
        self.inner.baml_http__send = {
            let t = instance.clone();
            Arc::new(move |heap, permit, args, ctx, call_id| {
                t.__glue_baml_http__send(heap, permit, args, ctx, call_id)
            })
        };
        self.inner.baml_http__send_sse = {
            let t = instance.clone();
            Arc::new(move |heap, permit, args, ctx, call_id| {
                t.__glue_baml_http__send_sse(heap, permit, args, ctx, call_id)
            })
        };
        self.inner.baml_http_response_new = {
            let t = instance.clone();
            Arc::new(move |heap, permit, args, ctx, call_id| {
                t.__glue_baml_http_response_new(heap, permit, args, ctx, call_id)
            })
        };
        self.inner.baml_http_response_new_streaming = {
            let t = instance.clone();
            Arc::new(move |heap, permit, args, ctx, call_id| {
                t.__glue_baml_http_response_new_streaming(heap, permit, args, ctx, call_id)
            })
        };
        self.inner.baml_http_tlsconfig__new = {
            let t = instance.clone();
            Arc::new(move |heap, permit, args, ctx, call_id| {
                t.__glue_baml_http_tlsconfig__new(heap, permit, args, ctx, call_id)
            })
        };
        self.inner.baml_http_server_bind = {
            let t = instance.clone();
            Arc::new(move |heap, permit, args, ctx, call_id| {
                t.__glue_baml_http_server_bind(heap, permit, args, ctx, call_id)
            })
        };
        self.inner.baml_http_server__serve = {
            let t = instance;
            Arc::new(move |heap, permit, args, ctx, call_id| {
                t.__glue_baml_http_server__serve(heap, permit, args, ctx, call_id)
            })
        };
        self
    }

    #[must_use]
    pub fn with_http_fetch_instance(
        mut self,
        instance: Arc<dyn io::IoNamespaceHttp + Send + Sync + 'static>,
    ) -> Self {
        self.inner.baml_http__fetch = {
            let t = instance.clone();
            Arc::new(move |heap, permit, args, ctx, call_id| {
                t.__glue_baml_http__fetch(heap, permit, args, ctx, call_id)
            })
        };
        self.inner.baml_http__send = {
            let t = instance;
            Arc::new(move |heap, permit, args, ctx, call_id| {
                t.__glue_baml_http__send(heap, permit, args, ctx, call_id)
            })
        };
        self
    }

    #[allow(clippy::needless_pass_by_value)]
    #[must_use]
    pub fn with_sys_instance(
        mut self,
        instance: Arc<dyn io::IoNamespaceSys + Send + Sync + 'static>,
    ) -> Self {
        self.inner.baml_sys_current_dir = {
            let t = instance.clone();
            Arc::new(move |heap, permit, args, ctx, call_id| {
                t.__glue_baml_sys_current_dir(heap, permit, args, ctx, call_id)
            })
        };
        self.inner.baml_sys_current_exe = {
            let t = instance.clone();
            Arc::new(move |heap, permit, args, ctx, call_id| {
                t.__glue_baml_sys_current_exe(heap, permit, args, ctx, call_id)
            })
        };
        self.inner.baml_sys_home_dir = {
            let t = instance.clone();
            Arc::new(move |heap, permit, args, ctx, call_id| {
                t.__glue_baml_sys_home_dir(heap, permit, args, ctx, call_id)
            })
        };
        self.inner.baml_sys_platform = {
            let t = instance.clone();
            Arc::new(move |heap, permit, args, ctx, call_id| {
                t.__glue_baml_sys_platform(heap, permit, args, ctx, call_id)
            })
        };
        self.inner.baml_sys_host_target = {
            let t = instance.clone();
            Arc::new(move |heap, permit, args, ctx, call_id| {
                t.__glue_baml_sys_host_target(heap, permit, args, ctx, call_id)
            })
        };
        self.inner.baml_sys_host_info = {
            let t = instance.clone();
            Arc::new(move |heap, permit, args, ctx, call_id| {
                t.__glue_baml_sys_host_info(heap, permit, args, ctx, call_id)
            })
        };
        self.inner.baml_sys__run = {
            let t = instance.clone();
            Arc::new(move |heap, permit, args, ctx, call_id| {
                t.__glue_baml_sys__run(heap, permit, args, ctx, call_id)
            })
        };
        self.inner.baml_sys__subprocess = {
            let t = instance.clone();
            Arc::new(move |heap, permit, args, ctx, call_id| {
                t.__glue_baml_sys__subprocess(heap, permit, args, ctx, call_id)
            })
        };
        self.inner.baml_sys__shell = {
            let t = instance.clone();
            Arc::new(move |heap, permit, args, ctx, call_id| {
                t.__glue_baml_sys__shell(heap, permit, args, ctx, call_id)
            })
        };
        self.inner.baml_sys__sleep = {
            let t = instance.clone();
            Arc::new(move |heap, permit, args, ctx, call_id| {
                t.__glue_baml_sys__sleep(heap, permit, args, ctx, call_id)
            })
        };
        self.inner.baml_sys_collect_garbage = {
            let t = instance.clone();
            Arc::new(move |heap, permit, args, ctx, call_id| {
                t.__glue_baml_sys_collect_garbage(heap, permit, args, ctx, call_id)
            })
        };
        self.inner.baml_sys_pid = {
            let t = instance;
            Arc::new(move |heap, permit, args, ctx, call_id| {
                t.__glue_baml_sys_pid(heap, permit, args, ctx, call_id)
            })
        };
        self
    }

    #[must_use]
    pub fn with_host_instance(
        mut self,
        instance: Arc<dyn io::IoNamespaceHost + Send + Sync + 'static>,
    ) -> Self {
        self.inner.baml_host__call_host_value = {
            let t = instance;
            Arc::new(move |heap, permit, args, ctx, call_id| {
                t.__glue_baml_host__call_host_value(heap, permit, args, ctx, call_id)
            })
        };
        self
    }

    #[must_use]
    pub fn with_time_instance(
        mut self,
        instance: Arc<dyn io::IoNamespaceTime + Send + Sync + 'static>,
    ) -> Self {
        self.inner.baml_time_instant_now = {
            let t = instance;
            Arc::new(move |heap, permit, args, ctx, call_id| {
                t.__glue_baml_time_instant_now(heap, permit, args, ctx, call_id)
            })
        };
        self
    }

    #[must_use]
    pub fn with_random_instance(
        mut self,
        instance: Arc<dyn io::IoNamespaceRandom + Send + Sync + 'static>,
    ) -> Self {
        self.inner.baml_random_systemrandom__random = {
            let t = instance.clone();
            Arc::new(move |heap, permit, args, ctx, call_id| {
                t.__glue_baml_random_systemrandom__random(heap, permit, args, ctx, call_id)
            })
        };
        self.inner.baml_random_systemrandom__random_int = {
            let t = instance;
            Arc::new(move |heap, permit, args, ctx, call_id| {
                t.__glue_baml_random_systemrandom__random_int(heap, permit, args, ctx, call_id)
            })
        };
        self
    }
}

impl Default for IoSysOpsBuilder {
    fn default() -> Self {
        Self::new()
    }
}

use ::bex_heap::{BexExternalValue, BexHeap};
use ::std::sync::Arc;
use ::sys_types::{
    CallId, LlmFunctionInfo, SysOpContext, SysOpOutput, VmBamlError, VmInternalError, VmPanic,
    VmRustFnError,
};
pub use io::SysOps;

pub type SysOpsBuilder = IoSysOpsBuilder;

impl io::IoNamespacePath for DefaultIoOps {
    fn join(
        &self,
        _heap: &Arc<BexHeap>,
        _call_id: CallId,
        _parts: Vec<String>,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<String> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "path".into(),
            message: "Operation not supported on this platform".into(),
        })
    }
    fn parent(
        &self,
        _heap: &Arc<BexHeap>,
        _call_id: CallId,
        _path: String,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<Option<String>> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "path".into(),
            message: "Operation not supported on this platform".into(),
        })
    }
    fn is_absolute(
        &self,
        _heap: &Arc<BexHeap>,
        _call_id: CallId,
        _path: String,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<bool> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "path".into(),
            message: "Operation not supported on this platform".into(),
        })
    }
    fn _absolute(
        &self,
        _heap: &Arc<BexHeap>,
        _call_id: CallId,
        _path: String,
        _base: Option<String>,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<String> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "path".into(),
            message: "Operation not supported on this platform".into(),
        })
    }
}

impl io::IoNamespaceArchive for DefaultIoOps {
    fn entries(
        &self,
        _: &Arc<BexHeap>,
        _: CallId,
        _: Vec<u8>,
        _: BexExternalValue,
        _: &SysOpContext,
    ) -> SysOpOutput<Vec<String>> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "archive".into(),
            message: "Operation not supported on this platform".into(),
        })
    }

    fn extract(
        &self,
        _heap: &Arc<BexHeap>,
        _call_id: CallId,
        _data: Vec<u8>,
        _format: BexExternalValue,
        _destination: String,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<()> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "archive".into(),
            message: "Operation not supported on this platform".into(),
        })
    }
    fn read_file(
        &self,
        _heap: &Arc<BexHeap>,
        _call_id: CallId,
        _data: Vec<u8>,
        _format: BexExternalValue,
        _name: String,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<Vec<u8>> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "archive".into(),
            message: "Operation not supported on this platform".into(),
        })
    }
}

#[cfg(test)]
mod tests {
    use bex_heap::HeapPermit;
    use bex_vm_types::SysOp;

    use super::*;

    fn test_heap() -> Arc<BexHeap> {
        BexHeap::new(vec![])
    }

    fn test_ctx() -> SysOpContext {
        SysOpContext::empty()
    }

    async fn test_permit() -> bex_heap::ActiveHeapPermit<()> {
        bex_heap::HeapPermitManager::new()
            .new_permit(())
            .await
            .acquire()
            .await
    }

    #[tokio::test]
    async fn test_host_unavailable_returns_panic() {
        use bex_vm_types::errors::{VmPanic, VmRustFnError};
        use sys_types::SysOpResult;

        let heap = test_heap();
        let ctx = test_ctx();
        let op = SysOps::host_unavailable(SysOp::BamlSysShell);
        let permit = test_permit().await;
        let result = op(&heap, permit.proof(), vec![], &ctx, CallId::next());
        match result {
            SysOpResult::Ready(Err(e)) => {
                assert!(matches!(
                    e.payload,
                    sys_types::OpErrorPayload::Vm(VmRustFnError::Panic(
                        VmPanic::HostUnavailable { .. }
                    ))
                ));
                assert_eq!(e.fn_name, SysOp::BamlSysShell);
            }
            _ => panic!("Expected HostUnavailable panic"),
        }
    }

    #[tokio::test]
    async fn test_all_host_unavailable() {
        use bex_vm_types::errors::{VmPanic, VmRustFnError};
        use sys_types::{OpError, SysOpResult};

        let heap = test_heap();
        let ctx = test_ctx();
        let ops = SysOps::all_host_unavailable();
        let permit = test_permit().await;

        let result = (ops.baml_fs_open)(&heap, permit.proof(), vec![], &ctx, CallId::next());
        assert!(matches!(
            result,
            SysOpResult::Ready(Err(OpError {
                fn_name: SysOp::BamlFsOpen,
                payload: sys_types::OpErrorPayload::Vm(VmRustFnError::Panic(
                    VmPanic::HostUnavailable { .. }
                )),
            }))
        ));

        let result = (ops.baml_sys__shell)(&heap, permit.proof(), vec![], &ctx, CallId::next());
        assert!(matches!(
            result,
            SysOpResult::Ready(Err(OpError {
                fn_name: SysOp::BamlSysShell,
                payload: sys_types::OpErrorPayload::Vm(VmRustFnError::Panic(
                    VmPanic::HostUnavailable { .. }
                )),
            }))
        ));
    }

    #[tokio::test]
    async fn test_sys_ops_get() {
        use sys_types::SysOpResult;

        let ops = SysOps::all_host_unavailable();
        let heap = test_heap();
        let ctx = test_ctx();
        let permit = test_permit().await;

        let fn_ptr = ops.get(SysOp::BamlFsOpen);
        let result = fn_ptr(&heap, permit.proof(), vec![], &ctx, CallId::next());
        assert!(matches!(result, SysOpResult::Ready(Err(_))));
    }
}
