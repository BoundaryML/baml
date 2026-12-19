use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
    fmt,
    sync::Arc,
};

use baml_type::{Literal, typetag::TypeTag};
use bex_heap::TlabHolder;
use bex_sap::{
    CompiledSapModel,
    baml_value::BamlValue,
    deserializer::{
        coercer::{ParsingContext, ParsingError, Rejections, shape_key},
        types::BamlValueWithFlags,
    },
    jsonish,
    sap_model::{ConvertError, NamedTy, NamedTyKind, ParseTy, TyResolvedRef, TypeCtx},
    to_baml_ty::ToBamlTy,
};
use bex_str::BexStr;
use bex_vm_types::{
    HeapPtr, RealizedTy, RootHaver, RootVisitor, TyTemplate, TypeHead,
    types::{Class, Object, Value},
};
use indexmap::IndexMap;
use sys_types::DefKey;

use super::{
    BamlNamespaceSap, BamlNamespaceSap_ParseCache, Continuation, NativeCallResult, PackageBamlImpl,
    copy,
};
use crate::{
    BexVm, definitions,
    errors::{VmBamlError, VmInternalError, VmPanic, VmRustFnError},
};

struct ParseCache {
    model: CompiledSapModel,
    has_shapes: bool,
}

impl bex_vm_types::BexRustData for ParseCache {
    fn measure(&self, _: &mut bex_vm_types::Meter) {
    }
}

impl BamlNamespaceSap for PackageBamlImpl {
    fn _new_parse_cache(vm: &mut BexVm) -> Result<Value, VmRustFnError> {
        let target = parse_target(vm)?;
        let (model, has_shapes) = build_model(vm, &target).map_err(|e| {
            parse_error(format!(
                "schema-aligned parsing cannot model this type: {e}"
            ))
        })?;
        let payload: Arc<dyn bex_vm_types::BexRustData> =
            Arc::new(ParseCache { model, has_shapes });
        Ok(copy::sap::ParseCache { payload }.to_value(vm, bex_vm_types::ThinVec::from([target])))
    }

    fn _reads_shapes(vm: &mut BexVm) -> Result<bool, VmRustFnError> {
        Ok(!shapes_reached(vm, &parse_target(vm)?).is_empty())
    }

    fn coerce(vm: &mut BexVm, value: &Value) -> NativeCallResult {
        let target = match parse_target(vm) {
            Ok(target) => target,
            Err(error) => return NativeCallResult::Error(error),
        };
        let (model, has_shapes) = match build_model(vm, &target) {
            Ok(built) => built,
            Err(e) => {
                return NativeCallResult::Error(parse_error(format!(
                    "schema-aligned parsing cannot model this type: {e}"
                )));
            }
        };
        let model = Arc::new(model);
        let json = match super::json::json_value_to_serde(vm, *value) {
            Ok(json) => json,
            Err(unrepresentable) => {
                return NativeCallResult::Error(parse_error(format!(
                    "schema-aligned parsing cannot read this value: {unrepresentable}"
                )));
            }
        };
        read(
            vm,
            &model,
            Input::Json(&json),
            has_shapes,
            target,
            Mode::Coerce,
            || Source::Json {
                model: Arc::clone(&model),
                json: json.clone(),
            },
        )
    }
}

impl BamlNamespaceSap_ParseCache for PackageBamlImpl {
    fn _parse_final(vm: &mut BexVm, cache: &Value, json: &BexStr) -> NativeCallResult {
        text_read(vm, *cache, json, Mode::Final)
    }

    fn _parse_partial(vm: &mut BexVm, cache: &Value, json: &BexStr) -> NativeCallResult {
        text_read(vm, *cache, json, Mode::Partial)
    }
}

fn text_read(vm: &mut BexVm, cache: Value, text: &BexStr, mode: Mode) -> NativeCallResult {
    let cache = vm
        .foreign_payload::<ParseCache>(&cache)
        .map_err(VmRustFnError::from)
        .and_then(|cache| {
            cache
                .model
                .resolved_target()
                .map_err(|e| llm_client(e.to_string()))?;
            Ok(cache)
        });
    match (cache, parse_target(vm)) {
        (Ok(cache), Ok(target)) => read(
            vm,
            &cache.model,
            Input::Text(text.as_str()),
            cache.has_shapes,
            target,
            mode,
            || Source::Text {
                cache: Arc::clone(&cache),
                text: text.as_str().to_string(),
            },
        ),
        (Err(error), _) | (_, Err(error)) => NativeCallResult::Error(error),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Final,
    Partial,
    Coerce,
}

impl Mode {
    fn is_done(self) -> bool {
        self != Mode::Partial
    }

    fn mismatch(self, message: String) -> VmRustFnError {
        match self {
            Mode::Coerce => parse_error(message),
            Mode::Final | Mode::Partial => llm_client(message),
        }
    }

    fn misaligned(self, error: &ParsingError) -> VmRustFnError {
        match self {
            Mode::Coerce => parse_error(located_message(error)),
            Mode::Final | Mode::Partial => llm_client(error.to_string()),
        }
    }

    fn no_value(self, vm: &mut BexVm) -> NativeCallResult {
        match self {
            Mode::Partial => {
                let no_yield = vm.lang_object(crate::lang_items::BAML_SAP_NO_YIELD);
                NativeCallResult::Done(Value::object(vm.alloc_instance(no_yield, Vec::new())))
            }
            Mode::Final => {
                NativeCallResult::Error(llm_client("SAP parse returned no value when complete"))
            }
            Mode::Coerce => {
                NativeCallResult::Error(parse_error("a complete value did not align to a value"))
            }
        }
    }
}

enum FirstRead {
    Value(Value),
    Shaped(Box<Parsed<'static>>),
}

fn read(
    vm: &mut BexVm,
    model: &CompiledSapModel,
    input: Input<'_>,
    has_shapes: bool,
    target: RealizedTy,
    mode: Mode,
    source: impl FnOnce() -> Source,
) -> NativeCallResult {
    let rejections = Rejections::new();
    let first = with_tree(model, input, mode, &rejections, |tree| {
        if has_shapes && has_shaped(tree) {
            return Ok(FirstRead::Shaped(Box::new(Parsed::of(tree)?.into_owned())));
        }
        let declarations = Declarations::reached_by(vm, &target)?;
        Ok(FirstRead::Value(to_heap(vm, tree, &declarations)?))
    });
    let tree = match first {
        Ok(Some(FirstRead::Value(value))) => return NativeCallResult::Done(value),
        Ok(Some(FirstRead::Shaped(tree))) => *tree,
        Ok(None) => return mode.no_value(vm),
        Err(error) => return NativeCallResult::Error(error),
    };
    let pending = tree.shaped_paths();
    ShapedRead {
        source: source(),
        target,
        mode,
        rejections,
        tree,
        pending,
        refused: Vec::new(),
        building: None,
        declarations: None,
    }
    .run(vm)
}

#[derive(Clone, Copy)]
enum Input<'a> {
    Text(&'a str),
    Json(&'a serde_json::Value),
}

fn with_tree<R>(
    model: &CompiledSapModel,
    input: Input<'_>,
    mode: Mode,
    rejections: &Rejections<NamedTy>,
    f: impl FnOnce(&BamlValueWithFlags<'_, '_, '_, NamedTy>) -> Result<R, VmRustFnError>,
) -> Result<Option<R>, VmRustFnError> {
    let value = match input {
        Input::Text(text) => {
            match jsonish::parse(text, jsonish::ParseOptions::default(), mode.is_done()) {
                Ok(value) => value,
                Err(e) if mode.is_done() => return Err(mode.mismatch(e.to_string())),
                Err(_) => return Ok(None),
            }
        }
        Input::Json(json) => parsed_tree(json),
    };
    let target = model
        .resolved_target()
        .map_err(|e| mode.mismatch(e.to_string()))?;
    let context = ParsingContext::new(model.db()).with_rejections(rejections);
    match TyResolvedRef::coerce(&context, target, &value) {
        Ok(Some(parsed)) => f(&parsed).map(Some),
        Ok(None) => Ok(None),
        Err(e) if mode.is_done() => Err(mode.misaligned(&e)),
        Err(_) => Ok(None),
    }
}

fn located_message(error: &ParsingError) -> String {
    use std::fmt::Write;
    let (error, path) = error.located();
    let mut message = error.reason.trim_end_matches('.').to_string();
    if !path.is_empty() {
        let _ = write!(message, " at {path}");
    }
    for cause in &error.causes {
        let _ = write!(message, "\n  - {}", cause.to_string().replace('\n', "\n  "));
    }
    message
}

fn has_shaped(value: &BamlValueWithFlags<'_, '_, '_, NamedTy>) -> bool {
    match &value.value {
        BamlValue::Shaped(_) => true,
        BamlValue::Array(array) => array.value.iter().any(has_shaped),
        BamlValue::Map(map) => map.value.values().any(has_shaped),
        BamlValue::Class(class) => class.value.values().any(has_shaped),
        _ => false,
    }
}

enum Source {
    Text {
        cache: Arc<ParseCache>,
        text: String,
    },
    Json {
        model: Arc<CompiledSapModel>,
        json: serde_json::Value,
    },
}

impl Source {
    fn model(&self) -> &CompiledSapModel {
        match self {
            Source::Text { cache, .. } => &cache.model,
            Source::Json { model, .. } => model,
        }
    }

    fn input(&self) -> Input<'_> {
        match self {
            Source::Text { text, .. } => Input::Text(text),
            Source::Json { json, .. } => Input::Json(json),
        }
    }
}

fn parse_target(vm: &BexVm) -> Result<RealizedTy, VmRustFnError> {
    vm.current_call_type_args().first().cloned().ok_or_else(|| {
        VmInternalError::SapValue {
            message: "a `baml.sap` native was called without its `T`".to_string(),
        }
        .into()
    })
}

struct ParseReach {
    classes: Vec<ReachedClass>,
    enums: Vec<TypeHead>,
    aliases: Vec<TypeHead>,
    interfaces: Vec<RealizedTy>,
    heads: Vec<TypeHead>,
    shapes: Vec<(RealizedTy, RealizedTy)>,
}

struct ReachedClass {
    head: TypeHead,
    args: Box<[RealizedTy]>,
    fields: Option<Vec<RealizedTy>>,
}

enum ReachError {
    NonRegular {
        class: String,
        from: String,
        to: String,
    },
    Arity {
        class: String,
        expected: usize,
        found: usize,
    },
    Shape(String),
}

impl fmt::Display for ReachError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NonRegular { class, from, to } => write!(
                f,
                "non-regular recursive generic class `{class}` expands from `{from}` to `{to}`"
            ),
            Self::Arity {
                class,
                expected,
                found,
            } => {
                let arguments = if *expected == 1 {
                    "argument"
                } else {
                    "arguments"
                };
                write!(
                    f,
                    "class `{class}` takes {expected} type {arguments}, but is given {found}"
                )
            }
            Self::Shape(message) => f.write_str(message),
        }
    }
}

type ReachOrigins = baml_type::template::TyTemplateOrigins<TypeHead>;

impl ParseReach {
    fn of(vm: &BexVm, target: &RealizedTy) -> Result<Self, ReachError> {
        let mut walk = ReachWalk {
            vm,
            seen_classes: HashSet::new(),
            seen_declarations: HashSet::new(),
            seen_heads: HashSet::new(),
            shape_checked: HashMap::new(),
            ancestry: Vec::new(),
            reach: ParseReach {
                classes: Vec::new(),
                enums: Vec::new(),
                aliases: Vec::new(),
                interfaces: Vec::new(),
                heads: Vec::new(),
                shapes: Vec::new(),
            },
        };
        walk.record_heads(target);
        walk.visit(target, &ReachOrigins::root())?;
        Ok(walk.reach)
    }
}

struct ReachWalk<'vm> {
    vm: &'vm BexVm,
    seen_classes: HashSet<(TypeHead, Box<[RealizedTy]>)>,
    seen_declarations: HashSet<TypeHead>,
    seen_heads: HashSet<TypeHead>,
    shape_checked: HashMap<RealizedTy, bool>,
    ancestry: Vec<(TypeHead, Box<[RealizedTy]>)>,
    reach: ParseReach,
}

impl ReachWalk<'_> {
    fn record_heads(&mut self, ty: &RealizedTy) {
        let Self {
            seen_heads, reach, ..
        } = self;
        ty.visit_heads(&mut |head: &TypeHead| {
            if seen_heads.insert(*head) {
                reach.heads.push(*head);
            }
        });
    }

    fn visit(&mut self, ty: &RealizedTy, origins: &ReachOrigins) -> Result<(), ReachError> {
        match ty {
            RealizedTy::Class(head, args) => self.visit_class(*head, args, origins),
            RealizedTy::Enum(_) if self.visit_shaped(ty)? => Ok(()),
            RealizedTy::Enum(head) | RealizedTy::EnumVariant(head, _) => {
                if self.seen_declarations.insert(*head) {
                    self.reach.enums.push(*head);
                }
                Ok(())
            }
            RealizedTy::TypeAlias(head) => {
                if !self.seen_declarations.insert(*head) {
                    return Ok(());
                }
                self.reach.aliases.push(*head);
                let Object::TypeAlias(alias) = self.vm.get_object(head.ptr()) else {
                    unreachable!("a type alias's head is a type alias: {head:?}")
                };
                self.record_heads(&alias.definition);
                self.visit(
                    &alias.definition,
                    &ReachOrigins::opaque(self.ancestry.len()),
                )
            }
            RealizedTy::Interface(..) => {
                if !self.reach.interfaces.contains(ty) {
                    self.reach.interfaces.push(ty.clone());
                }
                Ok(())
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
            RealizedTy::Null
            | RealizedTy::Unknown
            | RealizedTy::Int
            | RealizedTy::Bigint
            | RealizedTy::Float
            | RealizedTy::Bool
            | RealizedTy::String
            | RealizedTy::Uint8Array
            | RealizedTy::Literal(..)
            | RealizedTy::Function { .. }
            | RealizedTy::Future(..)
            | RealizedTy::Type
            | RealizedTy::Resource
            | RealizedTy::PromptAst
            | RealizedTy::Never => Ok(()),
        }
    }

    fn visit_class(
        &mut self,
        head: TypeHead,
        args: &[RealizedTy],
        origins: &ReachOrigins,
    ) -> Result<(), ReachError> {
        let class = reached_class(self.vm, head);
        if args.len() != class.generic_param_count {
            return Err(ReachError::Arity {
                class: baml_type::HeadDisplay::head_display_name(&head),
                expected: class.generic_param_count,
                found: args.len(),
            });
        }
        let args: Box<[RealizedTy]> = args
            .iter()
            .cloned()
            .map(RealizedTy::flatten_union)
            .collect();
        let identity = (head, args);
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
                return Err(ReachError::NonRegular {
                    class: baml_type::HeadDisplay::head_display_name(&head),
                    from: RealizedTy::Class(*ancestor, ancestor_args.clone()).to_string(),
                    to: RealizedTy::Class(head, identity.1).to_string(),
                });
            }
        }
        let Ok(class_fields) = class.buildable_fields() else {
            self.seen_classes.insert(identity.clone());
            let (head, args) = identity;
            self.reach.classes.push(ReachedClass {
                head,
                args,
                fields: None,
            });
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
            self.record_heads(field_ty);
            let field_origins =
                origins.through_field(&head, class.generic_param_count, &field.field_template);
            self.visit(field_ty, &field_origins)?;
        }
        let (head, args) = self
            .ancestry
            .pop()
            .unwrap_or_else(|| unreachable!("this visit pushed its own frame"));
        self.reach.classes.push(ReachedClass {
            head,
            args,
            fields: Some(fields),
        });
        Ok(())
    }
}

const MAX_SHAPED_TYPES: usize = 1024;

impl ReachWalk<'_> {
    fn visit_shaped(&mut self, ty: &RealizedTy) -> Result<bool, ReachError> {
        if let Some(&shaped) = self.shape_checked.get(ty) {
            return Ok(shaped);
        }
        let shape = crate::llm_shape::llm_shape(self.vm, ty)
            .map_err(|e| ReachError::Shape(e.to_string()))?;
        self.shape_checked.insert(ty.clone(), shape.is_some());
        let Some(shape) = shape else {
            return Ok(false);
        };
        if self.reach.shapes.len() >= MAX_SHAPED_TYPES {
            return Err(ReachError::Shape(format!(
                "the `baml.FromLlmOutput` shapes reached from `{ty}` reach more than \
                 {MAX_SHAPED_TYPES} types"
            )));
        }
        self.reach.shapes.push((ty.clone(), shape.clone()));
        self.record_heads(&shape);
        self.visit(&shape, &ReachOrigins::opaque(self.ancestry.len()))?;
        Ok(true)
    }
}

pub(crate) fn shapes_reached(vm: &BexVm, ty: &RealizedTy) -> Vec<(RealizedTy, RealizedTy)> {
    ParseReach::of(vm, ty)
        .map(|reach| reach.shapes)
        .unwrap_or_default()
}

fn reached_class(vm: &BexVm, head: TypeHead) -> &Class {
    let Object::Class(class) = vm.get_object(head.ptr()) else {
        unreachable!("a class type's head is a class: {head:?}")
    };
    class
}

fn model_name(class: &Class, args: &[RealizedTy]) -> NamedTy {
    NamedTy::class(
        DefKey::new(class.type_tag, class.name()),
        args.iter().map(definitions::lane_realized_ty),
    )
}

enum ModelError {
    Reach(ReachError),
    Convert(Box<ConvertError>),
}

impl fmt::Display for ModelError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Reach(e) => e.fmt(f),
            Self::Convert(e) => e.fmt(f),
        }
    }
}

fn build_model(vm: &BexVm, target: &RealizedTy) -> Result<(CompiledSapModel, bool), ModelError> {
    let reach = ParseReach::of(vm, target).map_err(ModelError::Reach)?;
    let has_shapes = !reach.shapes.is_empty();
    let defs = crate::json_defs::HeapDefs::output(vm);
    let classes = reach.classes.iter().map(|reached| {
        let class = reached_class(vm, reached.head);
        let Some(fields) = &reached.fields else {
            return (
                model_name(class, &reached.args),
                bex_sap::sap_model::ParseClass::RuntimeOwned,
            );
        };
        let unfillable = class
            .instance_fields()
            .iter()
            .zip(fields)
            .find(|(field, field_type)| {
                field.skip
                    && !baml_type::json_inhabit::has_empty_value(&defs, field_type.as_runtime_ty())
                        .unwrap_or(false)
            })
            .map(|(field, _)| field.name.clone());
        (
            model_name(class, &reached.args),
            definitions::parse_class(class, fields, unfillable),
        )
    });
    let mut enums = IndexMap::new();
    let mut aliases = HashMap::new();
    for head in &reach.enums {
        let Object::Enum(enm) = vm.get_object(head.ptr()) else {
            unreachable!("an enum type's head is an enum: {head:?}")
        };
        enums.insert(
            DefKey::new(enm.type_tag, enm.name()),
            definitions::enum_definition(enm),
        );
    }
    for head in &reach.aliases {
        let Object::TypeAlias(alias) = vm.get_object(head.ptr()) else {
            unreachable!("a type alias's head is a type alias: {head:?}")
        };
        aliases.insert(
            DefKey::new(alias.type_tag, alias.name()),
            definitions::lane_realized_ty(&alias.definition),
        );
    }
    let target = definitions::lane_realized_ty(target);
    let interfaces = reach.interfaces.iter().map(|interface| {
        NamedTy::of(&definitions::lane_realized_ty(interface))
            .unwrap_or_else(|| unreachable!("an interface type is named: {interface}"))
    });
    let shapes = reach.shapes.iter().map(|(ty, shape)| {
        (
            NamedTy::of(&definitions::lane_realized_ty(ty))
                .unwrap_or_else(|| unreachable!("a shaped type is a class or enum: {ty}")),
            definitions::lane_realized_ty(shape),
        )
    });
    CompiledSapModel::from_type_ctx(
        TypeCtx::new(classes, enums, &aliases, interfaces, shapes),
        target,
    )
    .map(|model| (model, has_shapes))
    .map_err(|e| ModelError::Convert(Box::new(e)))
}

fn parsed_tree(json: &serde_json::Value) -> jsonish::Value<'_> {
    use jsonish::CompletionState::Complete;
    match json {
        serde_json::Value::Null => jsonish::Value::Null,
        serde_json::Value::Bool(value) => jsonish::Value::Boolean(*value),
        serde_json::Value::Number(number) => jsonish::Value::Number(number.clone(), Complete),
        serde_json::Value::String(text) => jsonish::Value::String(text.as_str().into(), Complete),
        serde_json::Value::Array(items) => {
            jsonish::Value::Array(items.iter().map(parsed_tree).collect(), Complete)
        }
        serde_json::Value::Object(entries) => jsonish::Value::Object(
            entries
                .iter()
                .map(|(key, value)| (key.as_str().into(), parsed_tree(value)))
                .collect(),
            Complete,
        ),
    }
}

fn llm_client(message: impl Into<String>) -> VmRustFnError {
    VmBamlError::LlmClient {
        message: message.into(),
    }
    .into()
}

fn parse_error(message: impl Into<String>) -> VmRustFnError {
    VmBamlError::ParseError {
        message: message.into(),
    }
    .into()
}

struct Declarations(HashMap<TypeTag, HeapPtr>);

impl Declarations {
    fn reached_by(vm: &BexVm, target: &RealizedTy) -> Result<Self, VmRustFnError> {
        let reach = ParseReach::of(vm, target).map_err(|e| invariant(e.to_string()))?;
        Ok(Self(
            reach
                .heads
                .iter()
                .map(|head| (head.tag(), head.ptr()))
                .collect(),
        ))
    }

    fn get(&self, name: &DefKey) -> Result<HeapPtr, VmRustFnError> {
        self.0.get(&name.tag()).copied().ok_or_else(|| {
            invariant(format!(
                "the parsed value names `{name}`, which its target does not reach"
            ))
        })
    }

    fn realize(&self, ty: &ParseTy) -> Result<RealizedTy, VmRustFnError> {
        ty.try_map_heads(&mut |name: &DefKey| {
            self.get(name).map(|ptr| TypeHead::new(ptr, name.tag()))
        })
    }
}

fn invariant(message: String) -> VmRustFnError {
    VmInternalError::SapValue { message }.into()
}

enum Parsed<'s> {
    String(Cow<'s, str>),
    Int(i64),
    Bigint(num_bigint::BigInt),
    Float(f64),
    Bool(bool),
    Null,
    List {
        element: ParseTy,
        items: Vec<Parsed<'s>>,
    },
    Tuple {
        elements: Vec<ParseTy>,
        items: Vec<Parsed<'s>>,
    },
    Map {
        key: ParseTy,
        value: ParseTy,
        entries: Vec<(Cow<'s, str>, Parsed<'s>)>,
    },
    Enum {
        decl: DefKey,
        variant: String,
    },
    Class {
        name: NamedTy,
        fields: IndexMap<String, Parsed<'s>>,
    },
    Shaped {
        name: NamedTy,
        key: String,
        shape: Box<Parsed<'s>>,
    },
    Built(Value),
}

impl<'s> Parsed<'s> {
    fn of(value: &BamlValueWithFlags<'s, '_, '_, NamedTy>) -> Result<Self, VmRustFnError> {
        Ok(match &value.value {
            BamlValue::String(s) => Parsed::String(s.value.clone()),
            BamlValue::Int(i) => Parsed::Int(i.value),
            BamlValue::Bigint(b) => Parsed::Bigint(b.value.clone()),
            BamlValue::Float(f) => Parsed::Float(f.value),
            BamlValue::Bool(b) => Parsed::Bool(b.value),
            BamlValue::Null(_) => Parsed::Null,
            BamlValue::Media(_) => {
                return Err(invariant(
                    "the parser produced a media value, which it cannot parse".to_string(),
                ));
            }
            BamlValue::Array(array) => {
                let TyResolvedRef::Array(array_ty) = value.meta.ty else {
                    return Err(invariant(format!(
                        "a parsed list is typed `{}`, not as a list",
                        value.meta.ty.to_baml_ty()
                    )));
                };
                Parsed::List {
                    element: array_ty.ty.to_baml_ty(),
                    items: array
                        .value
                        .iter()
                        .map(Parsed::of)
                        .collect::<Result<_, _>>()?,
                }
            }
            BamlValue::Tuple(tuple) => Parsed::Tuple {
                elements: tuple_slot_types(value)?,
                items: tuple
                    .value
                    .iter()
                    .map(Parsed::of)
                    .collect::<Result<_, _>>()?,
            },
            BamlValue::Map(map) => {
                let TyResolvedRef::Map(map_ty) = value.meta.ty else {
                    return Err(invariant(format!(
                        "a parsed map is typed `{}`, not as a map",
                        value.meta.ty.to_baml_ty()
                    )));
                };
                Parsed::Map {
                    key: map_ty.key.to_baml_ty(),
                    value: map_ty.value.to_baml_ty(),
                    entries: map
                        .value
                        .iter()
                        .map(|(key, value)| Ok((key.clone(), Parsed::of(value)?)))
                        .collect::<Result<_, VmRustFnError>>()?,
                }
            }
            BamlValue::Enum(e) => Parsed::Enum {
                decl: e
                    .name
                    .decl()
                    .ok_or_else(|| invariant(format!("`{}` is not an enum", e.name)))?
                    .clone(),
                variant: e.value.to_string(),
            },
            BamlValue::Class(c) => Parsed::Class {
                name: c.name.clone(),
                fields: c
                    .value
                    .iter()
                    .map(|(name, value)| Ok(((*name).to_string(), Parsed::of(value)?)))
                    .collect::<Result<_, VmRustFnError>>()?,
            },
            BamlValue::Shaped(shaped) => Parsed::Shaped {
                name: shaped.name.clone(),
                key: shape_key(&shaped.value.value),
                shape: Box::new(Parsed::of(&shaped.value)?),
            },
            BamlValue::StreamState(_) => {
                return Err(invariant(
                    "the parser produced a stream state, which no target declares".to_string(),
                ));
            }
        })
    }

    fn into_owned(self) -> Parsed<'static> {
        match self {
            Parsed::String(s) => Parsed::String(Cow::Owned(s.into_owned())),
            Parsed::Int(i) => Parsed::Int(i),
            Parsed::Bigint(b) => Parsed::Bigint(b),
            Parsed::Float(f) => Parsed::Float(f),
            Parsed::Bool(b) => Parsed::Bool(b),
            Parsed::Null => Parsed::Null,
            Parsed::List { element, items } => Parsed::List {
                element,
                items: items.into_iter().map(Parsed::into_owned).collect(),
            },
            Parsed::Tuple { elements, items } => Parsed::Tuple {
                elements,
                items: items.into_iter().map(Parsed::into_owned).collect(),
            },
            Parsed::Map {
                key,
                value,
                entries,
            } => Parsed::Map {
                key,
                value,
                entries: entries
                    .into_iter()
                    .map(|(key, value)| (Cow::Owned(key.into_owned()), value.into_owned()))
                    .collect(),
            },
            Parsed::Enum { decl, variant } => Parsed::Enum { decl, variant },
            Parsed::Class { name, fields } => Parsed::Class {
                name,
                fields: fields
                    .into_iter()
                    .map(|(name, value)| (name, value.into_owned()))
                    .collect(),
            },
            Parsed::Shaped { name, key, shape } => Parsed::Shaped {
                name,
                key,
                shape: Box::new(shape.into_owned()),
            },
            Parsed::Built(value) => Parsed::Built(value),
        }
    }

    fn children(&self) -> Vec<&Parsed<'s>> {
        match self {
            Parsed::List { items, .. } | Parsed::Tuple { items, .. } => items.iter().collect(),
            Parsed::Map { entries, .. } => entries.iter().map(|(_, value)| value).collect(),
            Parsed::Class { fields, .. } => fields.values().collect(),
            Parsed::Shaped { shape, .. } => vec![shape],
            _ => Vec::new(),
        }
    }

    fn child_mut(&mut self, index: usize) -> Option<&mut Parsed<'s>> {
        match self {
            Parsed::List { items, .. } | Parsed::Tuple { items, .. } => items.get_mut(index),
            Parsed::Map { entries, .. } => entries.get_mut(index).map(|(_, value)| value),
            Parsed::Class { fields, .. } => fields.get_index_mut(index).map(|(_, value)| value),
            Parsed::Shaped { shape, .. } if index == 0 => Some(shape),
            _ => None,
        }
    }

    fn at_mut(&mut self, path: &[usize]) -> Option<&mut Parsed<'s>> {
        path.iter()
            .try_fold(self, |node, &index| node.child_mut(index))
    }

    fn shaped_paths(&self) -> Vec<Vec<usize>> {
        fn walk(node: &Parsed<'_>, path: &mut Vec<usize>, out: &mut Vec<Vec<usize>>) {
            for (index, child) in node.children().into_iter().enumerate() {
                path.push(index);
                walk(child, path, out);
                path.pop();
            }
            if matches!(node, Parsed::Shaped { .. }) {
                out.push(path.clone());
            }
        }
        let mut out = Vec::new();
        walk(self, &mut Vec::new(), &mut out);
        out.reverse();
        out
    }

    fn visit_roots(&mut self, visitor: &mut dyn RootVisitor) {
        if let Parsed::Built(value) = self {
            value.visit_roots(visitor);
        }
        let mut index = 0;
        while let Some(child) = self.child_mut(index) {
            child.visit_roots(visitor);
            index += 1;
        }
    }
}

fn to_heap(
    vm: &mut BexVm,
    value: &BamlValueWithFlags<'_, '_, '_, NamedTy>,
    declarations: &Declarations,
) -> Result<Value, VmRustFnError> {
    Ok(match &value.value {
        BamlValue::String(s) => Value::object(vm.alloc_string(s.value.as_ref())),
        BamlValue::Int(i) => vm.int_value(i.value),
        BamlValue::Bigint(b) => vm.try_alloc_bigint(Arc::new(b.value.clone()))?,
        BamlValue::Float(f) => vm.float_value(f.value),
        BamlValue::Bool(b) => Value::bool(b.value),
        BamlValue::Null(_) => Value::NULL,
        BamlValue::Media(_) => {
            return Err(invariant(
                "the parser produced a media value, which it cannot parse".to_string(),
            ));
        }
        BamlValue::Array(array) => {
            let TyResolvedRef::Array(array_ty) = value.meta.ty else {
                return Err(invariant(format!(
                    "a parsed list is typed `{}`, not as a list",
                    value.meta.ty.to_baml_ty()
                )));
            };
            let element = declarations.realize(&array_ty.ty.to_baml_ty())?;
            let items = array
                .value
                .iter()
                .map(|item| to_heap(vm, item, declarations))
                .collect::<Result<Vec<_>, _>>()?;
            Value::object(vm.alloc_array(element, items))
        }
        BamlValue::Tuple(tuple) => {
            let elements = tuple_slot_types(value)?
                .iter()
                .map(|element| declarations.realize(element))
                .collect::<Result<Vec<_>, _>>()?;
            let items = tuple
                .value
                .iter()
                .map(|item| to_heap(vm, item, declarations))
                .collect::<Result<Vec<_>, _>>()?;
            heap_tuple(vm, elements, items)?
        }
        BamlValue::Map(map) => {
            let TyResolvedRef::Map(map_ty) = value.meta.ty else {
                return Err(invariant(format!(
                    "a parsed map is typed `{}`, not as a map",
                    value.meta.ty.to_baml_ty()
                )));
            };
            let key = declarations.realize(&map_ty.key.to_baml_ty())?;
            let value_ty = declarations.realize(&map_ty.value.to_baml_ty())?;
            let mut entries = IndexMap::with_capacity(map.value.len());
            for (k, v) in &map.value {
                entries.insert(BexStr::from(k.as_ref()), to_heap(vm, v, declarations)?);
            }
            Value::object(vm.alloc_map(key, value_ty, entries))
        }
        BamlValue::Enum(e) => {
            let decl = e
                .name
                .decl()
                .ok_or_else(|| invariant(format!("`{}` is not an enum", e.name)))?;
            heap_variant(vm, declarations, decl, e.value)?
        }
        BamlValue::Class(c) => heap_instance(vm, declarations, c.name, |vm, field| {
            c.value
                .get(field)
                .map(|parsed| to_heap(vm, parsed, declarations))
        })?,
        BamlValue::Shaped(shaped) => {
            return Err(invariant(format!(
                "a `{}` shape value was allocated before `from_llm_output` built it",
                shaped.name
            )));
        }
        BamlValue::StreamState(_) => {
            return Err(invariant(
                "the parser produced a stream state, which no target declares".to_string(),
            ));
        }
    })
}

fn parsed_to_heap(
    vm: &mut BexVm,
    value: &Parsed<'_>,
    declarations: &Declarations,
) -> Result<Value, VmRustFnError> {
    Ok(match value {
        Parsed::String(s) => Value::object(vm.alloc_string(s.as_ref())),
        Parsed::Int(i) => vm.int_value(*i),
        Parsed::Bigint(b) => vm.try_alloc_bigint(Arc::new(b.clone()))?,
        Parsed::Float(f) => vm.float_value(*f),
        Parsed::Bool(b) => Value::bool(*b),
        Parsed::Null => Value::NULL,
        Parsed::List { element, items } => {
            let element = declarations.realize(element)?;
            let items = items
                .iter()
                .map(|item| parsed_to_heap(vm, item, declarations))
                .collect::<Result<Vec<_>, _>>()?;
            Value::object(vm.alloc_array(element, items))
        }
        Parsed::Tuple { elements, items } => {
            let elements = elements
                .iter()
                .map(|element| declarations.realize(element))
                .collect::<Result<Vec<_>, _>>()?;
            let items = items
                .iter()
                .map(|item| parsed_to_heap(vm, item, declarations))
                .collect::<Result<Vec<_>, _>>()?;
            heap_tuple(vm, elements, items)?
        }
        Parsed::Map {
            key,
            value,
            entries,
        } => {
            let (key, value_ty) = (declarations.realize(key)?, declarations.realize(value)?);
            let mut values = IndexMap::with_capacity(entries.len());
            for (k, v) in entries {
                values.insert(
                    BexStr::from(k.as_ref()),
                    parsed_to_heap(vm, v, declarations)?,
                );
            }
            Value::object(vm.alloc_map(key, value_ty, values))
        }
        Parsed::Enum { decl, variant } => heap_variant(vm, declarations, decl, variant)?,
        Parsed::Class { name, fields } => heap_instance(vm, declarations, name, |vm, field| {
            fields
                .get(field)
                .map(|parsed| parsed_to_heap(vm, parsed, declarations))
        })?,
        Parsed::Shaped { name, .. } => {
            return Err(invariant(format!(
                "a `{name}` shape value was allocated before `from_llm_output` built it"
            )));
        }
        Parsed::Built(value) => *value,
    })
}

fn tuple_slot_types(
    value: &BamlValueWithFlags<'_, '_, '_, NamedTy>,
) -> Result<Vec<ParseTy>, VmRustFnError> {
    let TyResolvedRef::Tuple(tuple_ty) = value.meta.ty else {
        return Err(invariant(format!(
            "a parsed tuple is typed `{}`, not as a tuple",
            value.meta.ty.to_baml_ty()
        )));
    };
    Ok(tuple_ty.items.iter().map(ToBamlTy::to_baml_ty).collect())
}

fn heap_tuple(
    vm: &mut BexVm,
    elements: Vec<RealizedTy>,
    items: Vec<Value>,
) -> Result<Value, VmRustFnError> {
    let tuple = bex_vm_types::Tuple::new(elements, items)
        .map_err(|err| invariant(format!("a parsed tuple does not fit its target: {err}")))?;
    Ok(Value::object(vm.tlab.alloc_tuple(tuple)))
}

fn heap_variant(
    vm: &mut BexVm,
    declarations: &Declarations,
    decl: &DefKey,
    variant: &str,
) -> Result<Value, VmRustFnError> {
    let enm = declarations.get(decl)?;
    let Object::Enum(declaration) = vm.get_object(enm) else {
        return Err(invariant(format!("`{decl}` is not an enum")));
    };
    let index = declaration
        .variants
        .iter()
        .position(|candidate| candidate.name == variant)
        .ok_or_else(|| invariant(format!("enum `{decl}` has no variant `{variant}`")))?;
    Ok(Value::object(vm.alloc_variant(enm, index)))
}

fn heap_instance(
    vm: &mut BexVm,
    declarations: &Declarations,
    name: &NamedTy,
    mut read: impl FnMut(&mut BexVm, &str) -> Option<Result<Value, VmRustFnError>>,
) -> Result<Value, VmRustFnError> {
    let NamedTyKind::Class(decl, args) = name.kind() else {
        return Err(invariant(format!("`{name}` is not a class")));
    };
    let class = declarations.get(decl)?;
    let type_args = args
        .iter()
        .map(|arg| declarations.realize(arg))
        .collect::<Result<Box<[_]>, _>>()?;
    let Object::Class(declaration) = vm.get_object(class) else {
        return Err(invariant(format!("`{name}` is not a class")));
    };
    let declared = declaration.buildable_fields().map_err(|unbuildable| {
        invariant(format!("a parse built `{name}`, which is {unbuildable:?}"))
    })?;
    let fields: Vec<(String, bool, TyTemplate)> = declared
        .iter()
        .map(|field| (field.name.clone(), field.skip, field.field_template.clone()))
        .collect();
    let mut values = Vec::with_capacity(fields.len());
    for (field, skip, field_template) in fields {
        let value = match read(vm, &field) {
            Some(value) => value?,
            None if skip => {
                let field_type = vm.realize_field_ty(&field_template, &type_args);
                skipped_field_default(vm, name, &field, &field_type)?
            }
            None => {
                return Err(invariant(format!(
                    "the parsed `{name}` has no field `{field}`"
                )));
            }
        };
        values.push(value);
    }
    Ok(Value::object(
        vm.tlab
            .alloc_instance_with_type_args(class, type_args, values),
    ))
}

struct ShapedRead {
    source: Source,
    target: RealizedTy,
    mode: Mode,
    rejections: Rejections<NamedTy>,
    tree: Parsed<'static>,
    pending: Vec<Vec<usize>>,
    refused: Vec<Vec<usize>>,
    building: Option<Vec<usize>>,
    declarations: Option<Declarations>,
}

impl ShapedRead {
    fn run(mut self, vm: &mut BexVm) -> NativeCallResult {
        let next = match self.next_call(vm) {
            Ok(next) => next,
            Err(error) => return NativeCallResult::Error(error),
        };
        match next {
            Some((callee, args, type_args)) => NativeCallResult::YieldToCall {
                callee,
                args,
                type_args,
                continuation: Box::new(self),
            },
            None if !self.refused.is_empty() => self.reparse(vm),
            None => {
                let declarations = self
                    .declarations
                    .as_ref()
                    .unwrap_or_else(|| unreachable!("the declarations were just read"));
                match parsed_to_heap(vm, &self.tree, declarations) {
                    Ok(value) => NativeCallResult::Done(value),
                    Err(error) => NativeCallResult::Error(error),
                }
            }
        }
    }

    #[allow(clippy::type_complexity)]
    fn next_call(
        &mut self,
        vm: &mut BexVm,
    ) -> Result<Option<(HeapPtr, Vec<Value>, Vec<RealizedTy>)>, VmRustFnError> {
        if self.declarations.is_none() {
            self.declarations = Some(Declarations::reached_by(vm, &self.target)?);
        }
        let declarations = self
            .declarations
            .as_ref()
            .unwrap_or_else(|| unreachable!("the declarations were just read"));
        while let Some(path) = self.pending.pop() {
            if self
                .refused
                .iter()
                .any(|refused| refused.len() > path.len() && refused.starts_with(&path))
            {
                self.refused.push(path);
                continue;
            }
            let Some(Parsed::Shaped { name, key, shape }) = self.tree.at_mut(&path) else {
                return Err(invariant(
                    "a pending shape value is not in the parsed tree".to_string(),
                ));
            };
            if self.rejections.contains_key(&(name.clone(), key.clone())) {
                self.refused.push(path);
                continue;
            }
            let ty = declarations.realize(&name.to_ty())?;
            let shape = parsed_to_heap(vm, shape, declarations)?;
            let build = build_function(vm)?;
            self.building = Some(path);
            return Ok(Some((build, vec![shape], vec![ty])));
        }
        Ok(None)
    }

    fn built(mut self, vm: &mut BexVm, built: Value) -> NativeCallResult {
        let Some(path) = self.building.take() else {
            return NativeCallResult::Error(invariant(
                "a shaped read resumed with no shape value being built".to_string(),
            ));
        };
        let Some(node) = self.tree.at_mut(&path) else {
            return NativeCallResult::Error(invariant(
                "the shape value being built is not in the parsed tree".to_string(),
            ));
        };
        match refusal(vm, built) {
            None => *node = Parsed::Built(built),
            Some(message) => {
                let Parsed::Shaped { name, key, .. } = node else {
                    return NativeCallResult::Error(invariant(
                        "the shape value being built is not a shape value".to_string(),
                    ));
                };
                self.rejections.insert((name.clone(), key.clone()), message);
                self.refused.push(path);
            }
        }
        self.run(vm)
    }

    fn reparse(mut self, vm: &mut BexVm) -> NativeCallResult {
        let tree = match with_tree(
            self.source.model(),
            self.source.input(),
            self.mode,
            &self.rejections,
            |tree| Ok(Parsed::of(tree)?.into_owned()),
        ) {
            Ok(Some(tree)) => tree,
            Ok(None) => return self.mode.no_value(vm),
            Err(error) => return NativeCallResult::Error(error),
        };
        self.pending = tree.shaped_paths();
        self.refused.clear();
        self.tree = tree;
        self.run(vm)
    }
}

impl RootHaver for ShapedRead {
    fn visit_roots(&mut self, visitor: &mut dyn RootVisitor) {
        let Self {
            source: _,
            target,
            mode: _,
            rejections: _,
            tree,
            pending: _,
            refused: _,
            building: _,
            declarations,
        } = self;
        *declarations = None;
        tree.visit_roots(visitor);
        target.visit_roots(visitor);
    }
}

impl Continuation for ShapedRead {
    fn call(self: Box<Self>, vm: &mut BexVm, value: Value) -> NativeCallResult {
        self.built(vm, value)
    }
}

fn build_function(vm: &BexVm) -> Result<HeapPtr, VmRustFnError> {
    let rejected = vm.lang_object(crate::lang_items::BAML_SAP_REJECTED);
    let Object::Class(class) = vm.get_object(rejected) else {
        return Err(invariant("`baml.sap._Rejected` is not a class".to_string()));
    };
    class
        .methods
        .iter()
        .find(|(name, _)| name.as_str() == "_build")
        .map(|(_, method)| method.function_ptr)
        .filter(|ptr| !ptr.is_null())
        .ok_or_else(|| invariant("`baml.sap._Rejected` has no `_build`".to_string()))
}

fn refusal(vm: &BexVm, value: Value) -> Option<String> {
    let instance = vm.get_instance(value.as_object_ptr()?)?;
    if instance.class() != vm.lang_object(crate::lang_items::BAML_SAP_REJECTED) {
        return None;
    }
    let message = instance.load_value(0);
    Some(
        vm.as_string(&message)
            .map(|message| message.as_str().to_string())
            .unwrap_or_default(),
    )
}

fn skipped_field_default(
    vm: &mut BexVm,
    class: &NamedTy,
    field: &str,
    field_type: &RealizedTy,
) -> Result<Value, VmRustFnError> {
    let no_default = |ty: &str| -> VmRustFnError {
        VmPanic::UserPanic {
            message: format!(
                "the `@skip` field `{class}.{field}` has type {ty}, which has no default value \
                 for schema-aligned parsing to fill in"
            ),
        }
        .into()
    };
    empty_value(vm, field_type, &mut Vec::new())?.ok_or_else(|| no_default(&field_type.to_string()))
}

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
            heap_tuple(vm, elements.to_vec(), items)?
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
