//! Pure `Ty` -> Python type-expression translation for the phase-G3
//! emitter rewrite.
//!
//! Rule sources:
//! - `.humanlayer/tasks/clientpython/09b-codegen-rules.md` §6, §9
//! - `.humanlayer/tasks/clientpython/11e-phaseg3-ty-translator.md`

use std::collections::BTreeMap;

use baml_base::{Literal, MediaKind, qualified_name::AI_STREAM_STREAM};
use baml_sdkgen_types::{ClassCrossing, Name, Ty};
use indexmap::IndexMap;

use crate::{
    names::PythonNames,
    py_string,
    routing::{LeafPath, route},
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TranslateCtx {
    pub(crate) current_leaf: LeafPath,
    pub(crate) self_ref: Option<SelfRef>,
    /// 18c: set when emitting the body of a recursive
    /// `typing_extensions.TypeAliasType` alias. The RHS of a
    /// `TypeAliasType(...)` call evaluates eagerly at module load, so
    /// every named reference in the body — same-leaf, cross-leaf,
    /// root-routed — must be emitted as a string forward-ref to avoid
    /// `NameError`. Same-leaf hoisting (recursive aliases land above
    /// the rest of the leaf) and `TYPE_CHECKING`-guarded cross-leaf
    /// imports both leave the names absent at line-eval time; the
    /// quoted form defers resolution until pydantic walks the alias
    /// later.
    pub(crate) defer_name_refs: bool,
    /// `.pyi`-only: maps each optional-argument `Ty::Function` in the leaf to
    /// the name of the `typing.Protocol` emitted for it. A function *type*
    /// (`typing.Callable[[…], R]`) cannot express per-parameter optionality,
    /// so a callback with optional params is rendered as a named Protocol
    /// whose `__call__` carries the precise signature; the type expression for
    /// such a callable is just that Protocol's name. Absent (`None`) in the
    /// runtime `.py` path, where callable types fall back to
    /// `typing.Callable[..., R]` (Protocol classes are stub-only).
    pub(crate) callback_protocols: Option<std::rc::Rc<IndexMap<Ty, String>>>,
    /// `.pyi`-only: maps each `Ty::Function` in the leaf whose values BAML
    /// makes to the name of the `typing.Protocol` emitted for it, which has
    /// the handle and the async entry path of a BAML closure.
    pub(crate) returned_protocols: Option<std::rc::Rc<IndexMap<Ty, String>>>,
    /// Rewrite source `ai.stream.Stream<T>` to the underlying host
    /// `_BamlStream` type. `Stream` is a host re-export rather than a normal
    /// generated class, so retaining the source spelling in annotations is
    /// not valid Python codegen.
    pub(crate) type_stream_accessors: bool,
    /// Stub-only: include the generated terminal marker in the raw-next stream
    /// type argument so `next()` is typed as `T | Done`. Runtime annotations
    /// keep only `T`; the `.pyi` is the authoritative public typing surface.
    pub(crate) include_stream_done: bool,
    /// Shared declaration/module projection. Translator-only unit tests may
    /// leave this unset to exercise the identity fallback.
    pub(crate) names: Option<std::rc::Rc<PythonNames>>,
    /// Raw `TypeVar` spelling -> projected Python spelling in this scope.
    pub(crate) type_var_names: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SelfRef {
    pub(crate) routed_leaf: LeafPath,
    pub(crate) bare_name: String,
}

/// Which side makes the function values of a type. It decides the Python
/// type of a callable: what it returns, and which Protocol names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CallableSide {
    /// The host may have made the callable: a function argument, a class
    /// field, a type alias. It may be an `async def`: the bridge runs the
    /// coroutine it returns to completion (`baml_bridge._dispatch`), so the
    /// return type admits that coroutine too.
    ///
    /// A position that either side fills (a field of a class that the host
    /// builds and that BAML returns) is on this side as well. A callable that
    /// BAML made is also a value of the host's type: it returns a coroutine
    /// of the value, and it takes every callback a host callable is given. So the host's
    /// type is the one that every value of the position has.
    Host,
    /// Only BAML makes the callable: a returned function, an argument of a
    /// host callback. Calling it is async, as for generated functions: the
    /// call returns a coroutine of the value (`call_sync` blocks instead).
    Baml,
}

impl CallableSide {
    /// The side that makes the parameters of a function this side makes.
    pub(crate) fn of_params(self) -> Self {
        match self {
            Self::Host => Self::Baml,
            Self::Baml => Self::Host,
        }
    }

    /// The Python return type of a callable this side makes, for a BAML
    /// return type rendered as `ret`.
    fn return_ty(self, ret: &str) -> String {
        match self {
            Self::Host => host_callback_return_ty(ret),
            Self::Baml => format!("typing.Coroutine[typing.Any, typing.Any, {ret}]"),
        }
    }
}

/// What a host callback may return for a BAML return type rendered as `ret`:
/// the value, or the coroutine of an `async def` callback. Spelled with
/// `typing.Union` so the annotation also evaluates where `X | Y` does not.
pub(crate) fn host_callback_return_ty(ret: &str) -> String {
    format!("typing.Union[{ret}, typing.Coroutine[typing.Any, typing.Any, {ret}]]")
}

/// The Python type of `ty` where the host supplies the value: a function
/// argument, a class field, a type alias.
pub(crate) fn translate_ty(ty: &Ty, ctx: &TranslateCtx) -> String {
    translate_ty_from(ty, ctx, CallableSide::Host)
}

/// Bridge3 `Ref(T)` return / getter / callback-parameter type for native `.pyi` stubs.
pub(crate) fn translate_ref_ty(ty: &Ty, ctx: &TranslateCtx) -> String {
    match ty {
        Ty::Int => "int".to_string(),
        Ty::Float => "float".to_string(),
        Ty::Bool => "bool".to_string(),
        Ty::Null | Ty::Never => "None".to_string(),
        Ty::String => "_StringRef".to_string(),
        Ty::Uint8Array => "_BytesRef".to_string(),
        Ty::Bigint => "_BigIntRef".to_string(),
        Ty::List(inner) => format!("_ListRef[{}]", translate_ref_ty(inner, ctx)),
        Ty::Map { key, value } => format!(
            "_MapRef[{}, {}]",
            translate_ty(key, ctx),
            translate_ref_ty(value, ctx)
        ),
        Ty::Tuple(_) => "_TupleRef".to_string(),
        Ty::Future(ok, _) => format!("_FutureRef[{}]", translate_ref_ty(ok, ctx)),
        Ty::Class(name, args)
            if args.is_empty() && ctx.names.as_deref().is_some_and(|n| n.has_class_ref(name)) =>
        {
            format!("{}Ref", translate_ty(ty, ctx))
        }
        Ty::TypeAlias(name) => {
            if let Some(target) = ctx.names.as_deref().and_then(|n| n.type_alias_target(name)) {
                translate_ref_ty(target, ctx)
            } else {
                translate_ty(ty, ctx)
            }
        }
        Ty::Union(items) => {
            let non_null: Vec<&Ty> = items.iter().filter(|t| !matches!(t, Ty::Null)).collect();
            if non_null.len() == 1 && non_null.len() < items.len() {
                format!("typing.Optional[{}]", translate_ref_ty(non_null[0], ctx))
            } else {
                format!(
                    "typing.Union[{}]",
                    items
                        .iter()
                        .map(|item| translate_ref_ty(item, ctx))
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            }
        }
        _ => translate_ty_from(ty, ctx, CallableSide::Baml),
    }
}

/// Bridge3 `Mixed(T)` input type for native `.pyi` stubs (accepts native value or `*Ref`).
pub(crate) fn translate_mixed_ty(ty: &Ty, ctx: &TranslateCtx) -> String {
    match ty {
        Ty::String => "str | _StringRef".to_string(),
        Ty::Uint8Array => "bytes | _BytesRef".to_string(),
        Ty::Bigint => "int | _BigIntRef".to_string(),
        Ty::List(inner) => format!(
            "typing.Sequence[{}] | _ListRef[{}]",
            translate_mixed_ty(inner, ctx),
            translate_ref_ty(inner, ctx)
        ),
        Ty::Map { key, value } => format!(
            "typing.Mapping[{}, {}] | _MapRef[{}, {}]",
            translate_ty(key, ctx),
            translate_mixed_ty(value, ctx),
            translate_ty(key, ctx),
            translate_ref_ty(value, ctx)
        ),
        Ty::Tuple(items) => {
            let tuple_ty = if items.is_empty() {
                "tuple[()]".to_string()
            } else {
                format!(
                    "tuple[{}]",
                    items
                        .iter()
                        .map(|item| translate_mixed_ty(item, ctx))
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            };
            format!("{tuple_ty} | _TupleRef")
        }
        Ty::Function { params, ret, .. } => {
            if let Some(name) = ctx.callback_protocols.as_ref().and_then(|map| map.get(ty)) {
                return name.clone();
            }
            let has_optional = params
                .iter()
                .any(|param| param.mode == baml_sdkgen_types::CodegenFunctionParamMode::Optional);
            let ret_py = host_callback_return_ty(&translate_mixed_ty(ret, ctx));
            if has_optional {
                format!("typing.Callable[..., {ret_py}]")
            } else {
                format!(
                    "typing.Callable[[{}], {ret_py}]",
                    params
                        .iter()
                        .map(|param| translate_ref_ty(&param.ty, ctx))
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            }
        }
        Ty::Future(ok, _) => format!("_FutureRef[{}]", translate_ref_ty(ok, ctx)),
        Ty::Class(name, args)
            if args.is_empty() && ctx.names.as_deref().is_some_and(|n| n.has_class_ref(name)) =>
        {
            let plain = translate_ty(ty, ctx);
            format!("{plain} | {plain}Ref")
        }
        Ty::TypeAlias(name) => {
            if let Some(target) = ctx.names.as_deref().and_then(|n| n.type_alias_target(name)) {
                translate_mixed_ty(target, ctx)
            } else {
                translate_ty(ty, ctx)
            }
        }
        Ty::Union(items) => {
            let non_null: Vec<&Ty> = items.iter().filter(|t| !matches!(t, Ty::Null)).collect();
            if non_null.len() == 1 && non_null.len() < items.len() {
                format!("typing.Optional[{}]", translate_mixed_ty(non_null[0], ctx))
            } else {
                format!(
                    "typing.Union[{}]",
                    items
                        .iter()
                        .map(|item| translate_mixed_ty(item, ctx))
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            }
        }
        _ => translate_ty_from(ty, ctx, CallableSide::Host),
    }
}

/// The Python type of a parameter of a host callback: BAML supplies the value.
pub(crate) fn translate_callback_param_ty(ty: &Ty, ctx: &TranslateCtx) -> String {
    translate_ty_from(ty, ctx, CallableSide::Baml)
}

fn translate_ty_from(ty: &Ty, ctx: &TranslateCtx, side: CallableSide) -> String {
    match ty {
        Ty::Int => "int".to_string(),
        Ty::Bigint => "int".to_string(),
        Ty::Float => "float".to_string(),
        Ty::String => "str".to_string(),
        Ty::Bool => "bool".to_string(),
        Ty::Null => "None".to_string(),
        Ty::Literal(Literal::Int(value), ..) => format!("typing.Literal[{value}]"),
        Ty::Literal(Literal::Bigint(value), ..) => format!("typing.Literal[{value}]"),
        Ty::Literal(Literal::String(value), ..) => {
            format!("typing.Literal[{}]", py_string(value))
        }
        Ty::Literal(Literal::Bool(true), ..) => "typing.Literal[True]".to_string(),
        Ty::Literal(Literal::Bool(false), ..) => "typing.Literal[False]".to_string(),
        // Python does not allow float parameters to typing.Literal.
        Ty::Literal(Literal::Float(_), ..) => "typing.Any".to_string(),
        Ty::Uint8Array => "bytes".to_string(),
        Ty::Media(MediaKind::Image) => media_ref("Image", ctx),
        Ty::Media(MediaKind::Audio) => media_ref("Audio", ctx),
        Ty::Media(MediaKind::Video) => media_ref("Video", ctx),
        Ty::Media(MediaKind::Pdf) => media_ref("Pdf", ctx),
        Ty::Media(MediaKind::Generic) => "typing.Any".to_string(),
        Ty::Class(name, args) => {
            if is_host_value(name, ctx.names.as_deref()) {
                debug_assert!(args.is_empty(), "`{name}` takes no type arguments");
                return "_BamlPyHandle".to_string();
            }
            if ctx.type_stream_accessors
                && is_ai_stream_type(name)
                && let [value] = &**args
            {
                let stream_type = translate_ty_from(value, ctx, side);
                let yield_type = translate_stream_yield_ty(value, ctx, side);
                let next_type = if ctx.include_stream_done {
                    let done = if ctx.current_leaf.segments == ["ai", "stream"] {
                        "Done"
                    } else {
                        "_BamlStreamDone"
                    };
                    format!("typing.Union[{stream_type}, {done}]")
                } else {
                    stream_type
                };
                return format!(
                    "_BamlStream[{}, {}, {}]",
                    next_type,
                    yield_type,
                    translate_ty_from(value, ctx, side),
                );
            }
            let arg_strs: Vec<String> = args
                .iter()
                .map(|a| translate_ty_from(a, ctx, side))
                .collect();
            render_name_ref_or_self_ref(name, ctx, &arg_strs.join(", "))
        }
        Ty::TypeAlias(name) => render_name_ref_or_self_ref(name, ctx, ""),
        Ty::Enum(name) | Ty::EnumVariant(name, _) => {
            let head = render_name_ref(name, ctx);
            if should_defer_name_ref(ctx) {
                py_string(&head)
            } else {
                head
            }
        }
        Ty::TypeVar(name) => ctx
            .type_var_names
            .get(name.as_str())
            .cloned()
            .unwrap_or_else(|| name.as_str().to_string()),
        Ty::List(inner) => format!("typing.List[{}]", translate_ty_from(inner, ctx, side)),
        Ty::Map { key, value, .. } => {
            format!(
                "typing.Dict[{}, {}]",
                translate_ty_from(key, ctx, side),
                translate_ty_from(value, ctx, side)
            )
        }
        Ty::Tuple(items) => format!(
            "typing.Tuple[{}]",
            items
                .iter()
                .map(|item| translate_ty_from(item, ctx, side))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        Ty::Union(items) => {
            // `T | null` (a single non-null member plus null) is optionality —
            // emit idiomatic `typing.Optional[T]`. Multi-member nullable unions
            // fall through to `typing.Union[A, B, None]` (Null → "None").
            let non_null: Vec<&Ty> = items.iter().filter(|t| !matches!(t, Ty::Null)).collect();
            if non_null.len() == 1 && non_null.len() < items.len() {
                format!(
                    "typing.Optional[{}]",
                    translate_ty_from(non_null[0], ctx, side)
                )
            } else {
                format!(
                    "typing.Union[{}]",
                    items
                        .iter()
                        .map(|item| translate_ty_from(item, ctx, side))
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            }
        }
        Ty::Unknown
        | Ty::AssociatedTypeProjection { .. }
        | Ty::Interface(..)
        | Ty::Type
        | Ty::Resource
        | Ty::PromptAst => "typing.Any".to_string(),
        Ty::Future(ok, _) => format!("_FutureRef[{}]", translate_ref_ty(ok, ctx)),
        Ty::Function { params, ret, .. } => {
            // A callable that `typing.Callable` cannot describe is emitted as
            // a named `typing.Protocol`, and the type expression here is that
            // Protocol's name: a host callback with optional params, and
            // every callable that BAML makes.
            let protocols = match side {
                CallableSide::Host => &ctx.callback_protocols,
                CallableSide::Baml => &ctx.returned_protocols,
            };
            if let Some(name) = protocols.as_ref().and_then(|map| map.get(ty)) {
                return name.clone();
            }
            let has_optional = params
                .iter()
                .any(|param| param.mode == baml_sdkgen_types::CodegenFunctionParamMode::Optional);
            if has_optional {
                // Runtime `.py` path (no Protocol map): `typing.Callable` can't
                // express per-param optionality, so widen the arg list.
                format!(
                    "typing.Callable[..., {}]",
                    side.return_ty(&translate_ty_from(ret, ctx, side))
                )
            } else {
                format!(
                    "typing.Callable[[{}], {}]",
                    params
                        .iter()
                        .map(|param| translate_ty_from(&param.ty, ctx, side.of_params()))
                        .collect::<Vec<_>>()
                        .join(", "),
                    side.return_ty(&translate_ty_from(ret, ctx, side))
                )
            }
        }
        Ty::Never => "None".to_string(),
    }
}

/// Whether the class `name` is a host's own value, which crosses as the
/// host's handle to it and so renders as the runtime's `_BamlPyHandle`.
/// Without the declaration projection (translator-only unit tests) no class
/// is.
pub(crate) fn is_host_value(name: &Name, names: Option<&PythonNames>) -> bool {
    match names.and_then(|names| names.crossing(name)) {
        Some(ClassCrossing::HostValue) => true,
        Some(
            ClassCrossing::Fields
            | ClassCrossing::Opaque
            | ClassCrossing::Stream
            | ClassCrossing::FunctionSpec
            | ClassCrossing::Media(_)
            | ClassCrossing::Prompt,
        )
        | None => false,
    }
}

/// Async iteration consumes the raw `next()` protocol: `Done` terminates the
/// iterator and top-level null partials are skipped. Render the value that can
/// actually reach the loop body rather than reusing the broader next type.
fn translate_stream_yield_ty(ty: &Ty, ctx: &TranslateCtx, side: CallableSide) -> String {
    match ty {
        Ty::Null => "typing_extensions.Never".to_string(),
        Ty::Union(items) => {
            let non_null = items
                .iter()
                .filter(|item| !matches!(item, Ty::Null))
                .collect::<Vec<_>>();
            match non_null.as_slice() {
                [] => "typing_extensions.Never".to_string(),
                [only] => translate_ty_from(only, ctx, side),
                many => format!(
                    "typing.Union[{}]",
                    many.iter()
                        .map(|item| translate_ty_from(item, ctx, side))
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            }
        }
        _ => translate_ty_from(ty, ctx, side),
    }
}

pub(crate) fn is_ai_stream_type(name: &Name) -> bool {
    name.to_string() == AI_STREAM_STREAM
}

fn render_name_ref_or_self_ref(name: &Name, ctx: &TranslateCtx, generic_args: &str) -> String {
    let head = render_name_ref(name, ctx);
    let full = if generic_args.is_empty() {
        head
    } else {
        format!("{head}[{generic_args}]")
    };
    if should_quote_self_ref(name, ctx) || should_defer_name_ref(ctx) {
        py_string(&full)
    } else {
        full
    }
}

fn should_quote_self_ref(name: &Name, ctx: &TranslateCtx) -> bool {
    match &ctx.self_ref {
        Some(self_ref) => {
            routed_leaf(name, ctx) == self_ref.routed_leaf
                && projected_bare_name(name, ctx) == self_ref.bare_name
        }
        None => false,
    }
}

/// 18c: in a recursive-alias body, every named reference is emitted as
/// a string forward-ref. The body is the RHS of a `TypeAliasType(...)`
/// call which evaluates eagerly at module load, but the names it can
/// touch are unavailable then:
///
/// - same-leaf names: the recursive alias is hoisted to the top of
///   the leaf, so the class/alias/enum being referenced may not yet
///   be defined when this line runs.
/// - cross-leaf and root-routed names: their imports live under
///   `if typing.TYPE_CHECKING:` (false at runtime), so the symbols
///   aren't present in the module's runtime globals.
///
/// Quoting them as forward-ref strings defers resolution to pydantic's
/// schema-build pass, which walks the alias lazily.
fn should_defer_name_ref(ctx: &TranslateCtx) -> bool {
    ctx.defer_name_refs
}

fn media_ref(bare: &str, ctx: &TranslateCtx) -> String {
    let name = Name::new(
        baml_base::Name::new("baml"),
        vec![baml_base::Name::new("media")],
        baml_base::Name::new(bare),
    );
    render_name_ref(&name, ctx)
}

fn render_name_ref(name: &Name, ctx: &TranslateCtx) -> String {
    let routed_leaf = routed_leaf(name, ctx);
    let bare_name = projected_bare_name(name, ctx);
    if routed_leaf == ctx.current_leaf || routed_leaf.segments.is_empty() {
        bare_name
    } else {
        format!("{}.{}", routed_leaf.segments.join("."), bare_name)
    }
}

fn routed_leaf(name: &Name, ctx: &TranslateCtx) -> LeafPath {
    ctx.names
        .as_ref()
        .map_or_else(|| route(name), |names| names.route(name))
}

fn projected_bare_name(name: &Name, ctx: &TranslateCtx) -> String {
    ctx.names.as_ref().map_or_else(
        || name.name().to_string(),
        |names| names.symbol(name).into_owned(),
    )
}

/// The Python type of `ty` where BAML supplies the value: what a function
/// returns. Function values returned by BAML expose controls and an async
/// entry path.
pub(crate) fn translate_return_ty(ty: &Ty, ctx: &TranslateCtx) -> String {
    translate_ty_from(ty, ctx, CallableSide::Baml)
}

#[cfg(test)]
mod tests {
    use baml_base::Name as BaseName;
    use pretty_assertions::assert_eq;

    use super::*;

    struct Case {
        label: &'static str,
        ty: Ty,
        ctx: TranslateCtx,
        expected: &'static str,
    }

    fn leaf(segments: &[&str]) -> LeafPath {
        LeafPath {
            segments: segments.iter().map(ToString::to_string).collect(),
        }
    }

    fn ctx(segments: &[&str]) -> TranslateCtx {
        TranslateCtx {
            current_leaf: leaf(segments),
            self_ref: None,
            defer_name_refs: false,
            callback_protocols: None,
            returned_protocols: None,
            type_stream_accessors: false,
            include_stream_done: false,
            names: None,
            type_var_names: BTreeMap::new(),
        }
    }

    fn ctx_with_self(
        current_segments: &[&str],
        self_segments: &[&str],
        bare_name: &str,
    ) -> TranslateCtx {
        TranslateCtx {
            current_leaf: leaf(current_segments),
            defer_name_refs: false,
            callback_protocols: None,
            returned_protocols: None,
            type_stream_accessors: false,
            include_stream_done: false,
            self_ref: Some(SelfRef {
                routed_leaf: leaf(self_segments),
                bare_name: bare_name.to_string(),
            }),
            names: None,
            type_var_names: BTreeMap::new(),
        }
    }

    /// Mirrors how `render_type_alias` builds the ctx for a recursive
    /// alias's RHS: `defer_name_refs` is on, `self_ref` is set, and
    /// every named leaf in the body becomes a string forward-ref.
    fn ctx_recursive_alias_body(
        current_segments: &[&str],
        self_segments: &[&str],
        bare_name: &str,
    ) -> TranslateCtx {
        TranslateCtx {
            current_leaf: leaf(current_segments),
            defer_name_refs: true,
            callback_protocols: None,
            returned_protocols: None,
            type_stream_accessors: false,
            include_stream_done: false,
            self_ref: Some(SelfRef {
                routed_leaf: leaf(self_segments),
                bare_name: bare_name.to_string(),
            }),
            names: None,
            type_var_names: BTreeMap::new(),
        }
    }

    fn name(pkg: &str, namespace_path: &[&str], bare_name: &str) -> Name {
        Name::new(
            BaseName::new(pkg),
            namespace_path
                .iter()
                .map(|segment| BaseName::new(*segment))
                .collect(),
            BaseName::new(bare_name),
        )
    }
    fn class_ty(name: Name, args: Vec<Ty>) -> Ty {
        Ty::Class(name, args.into())
    }
    fn enum_ty(name: Name) -> Ty {
        Ty::Enum(name)
    }
    fn alias_ty(name: Name) -> Ty {
        Ty::TypeAlias(name)
    }
    fn type_var(name: BaseName) -> Ty {
        Ty::TypeVar(baml_sdkgen_types::ParamTy::new(0, name))
    }
    fn list(inner: Box<Ty>) -> Ty {
        Ty::List(inner)
    }
    fn union(members: Vec<Ty>) -> Ty {
        Ty::Union(members.into())
    }
    fn media(kind: MediaKind) -> Ty {
        Ty::Media(kind)
    }
    fn literal(value: Literal) -> Ty {
        Ty::Literal(value, baml_sdkgen_types::Freshness::Regular)
    }
    fn baml_options() -> Ty {
        class_ty(name("baml", &[], "Options"), Vec::new())
    }
    fn callable(params: Vec<baml_sdkgen_types::CallableParam>, ret: Box<Ty>) -> Ty {
        Ty::Function {
            params: params.into(),
            ret,
            throws: Box::new(Ty::Never),
        }
    }

    fn callable_param(ty: Ty) -> baml_sdkgen_types::CallableParam {
        baml_sdkgen_types::CallableParam {
            name: None,
            ty,
            mode: baml_sdkgen_types::CodegenFunctionParamMode::Required,
        }
    }

    fn optional_callable_param(name: &str, ty: Ty) -> baml_sdkgen_types::CallableParam {
        baml_sdkgen_types::CallableParam {
            name: Some(BaseName::new(name)),
            ty,
            mode: baml_sdkgen_types::CodegenFunctionParamMode::Optional,
        }
    }

    fn assert_ty(case: &Case) {
        check_exhaustive(&case.ty);
        assert_eq!(
            translate_ty(&case.ty, &case.ctx),
            case.expected,
            "mismatch for case {}",
            case.label
        );
    }

    fn check_exhaustive(ty: &Ty) {
        match ty {
            Ty::Int
            | Ty::Bigint
            | Ty::Float
            | Ty::String
            | Ty::Bool
            | Ty::Null
            | Ty::Literal(..)
            | Ty::Uint8Array
            | Ty::Media(..)
            | Ty::Class(..)
            | Ty::Interface(..)
            | Ty::Enum(..)
            | Ty::EnumVariant(..)
            | Ty::TypeAlias(..)
            | Ty::TypeVar(..)
            | Ty::List(..)
            | Ty::Map { .. }
            | Ty::Union(..)
            | Ty::Tuple(..)
            | Ty::Unknown
            | Ty::AssociatedTypeProjection { .. }
            | Ty::Function { .. }
            | Ty::Future(..)
            | Ty::Never
            | Ty::Type
            | Ty::Resource
            | Ty::PromptAst => {}
        }
    }

    /// A function that BAML returns is BAML-made: a call returns a coroutine
    /// of the value. The callbacks the host passes into it are host-made.
    #[test]
    fn returned_callable_returns_its_value_and_takes_host_callbacks() {
        let returned = callable(
            vec![callable_param(callable(
                vec![callable_param(Ty::Int)],
                Box::new(Ty::String),
            ))],
            Box::new(Ty::Bool),
        );
        assert_eq!(
            translate_return_ty(&returned, &ctx(&["lorem"])),
            "typing.Callable[[typing.Callable[[int], typing.Union[str, typing.Coroutine[typing.Any, typing.Any, str]]]], typing.Coroutine[typing.Any, typing.Any, bool]]",
        );
        assert_eq!(
            translate_callback_param_ty(&returned, &ctx(&["lorem"])),
            "typing.Callable[[typing.Callable[[int], typing.Union[str, typing.Coroutine[typing.Any, typing.Any, str]]]], typing.Coroutine[typing.Any, typing.Any, bool]]",
        );
    }

    /// A callable is named by the Protocol of the side that makes it, at
    /// every depth: the same function type is a different Python type as a
    /// host callback and as a BAML closure.
    #[test]
    fn callable_takes_the_protocol_of_the_side_that_makes_it() {
        let optional = callable(
            vec![
                callable_param(Ty::Int),
                optional_callable_param("limit", Ty::Int),
            ],
            Box::new(Ty::String),
        );
        let mut ctx = ctx(&["lorem"]);
        ctx.callback_protocols = Some(std::rc::Rc::new(IndexMap::from([(
            optional.clone(),
            "_HostCallback".to_string(),
        )])));
        ctx.returned_protocols = Some(std::rc::Rc::new(IndexMap::from([(
            optional.clone(),
            "_BamlReturned1".to_string(),
        )])));

        assert_eq!(translate_ty(&optional, &ctx), "_HostCallback");
        assert_eq!(translate_return_ty(&optional, &ctx), "_BamlReturned1");
        assert_eq!(
            translate_callback_param_ty(&optional, &ctx),
            "_BamlReturned1"
        );

        // A host callback is handed a BAML closure, and returns a host one.
        let takes = callable(vec![callable_param(optional.clone())], Box::new(Ty::Bool));
        assert_eq!(
            translate_ty(&takes, &ctx),
            "typing.Callable[[_BamlReturned1], typing.Union[bool, typing.Coroutine[typing.Any, typing.Any, bool]]]",
        );
        let gives = callable(vec![], Box::new(optional.clone()));
        assert_eq!(
            translate_ty(&gives, &ctx),
            "typing.Callable[[], typing.Union[_HostCallback, typing.Coroutine[typing.Any, typing.Any, _HostCallback]]]",
        );
        // A list keeps the side of the value that holds it.
        assert_eq!(
            translate_return_ty(&list(Box::new(optional)), &ctx),
            "typing.List[_BamlReturned1]",
        );
    }

    #[test]
    fn translate_ty_covers_phase_g3_matrix() {
        let cases = vec![
            Case {
                label: "int",
                ty: Ty::Int,
                ctx: ctx(&["lorem"]),
                expected: "int",
            },
            Case {
                label: "float",
                ty: Ty::Float,
                ctx: ctx(&["lorem"]),
                expected: "float",
            },
            Case {
                label: "string",
                ty: Ty::String,
                ctx: ctx(&["lorem"]),
                expected: "str",
            },
            Case {
                label: "bool",
                ty: Ty::Bool,
                ctx: ctx(&["lorem"]),
                expected: "bool",
            },
            Case {
                label: "null",
                ty: Ty::Null,
                ctx: ctx(&["lorem"]),
                expected: "None",
            },
            Case {
                label: "uint8array",
                ty: Ty::Uint8Array,
                ctx: ctx(&["lorem"]),
                expected: "bytes",
            },
            Case {
                label: "unknown",
                ty: Ty::Unknown,
                ctx: ctx(&["lorem"]),
                expected: "typing.Any",
            },
            Case {
                label: "baml options",
                ty: baml_options(),
                ctx: ctx(&["lorem"]),
                expected: "baml.Options",
            },
            Case {
                label: "literal int",
                ty: literal(Literal::Int(42)),
                ctx: ctx(&["lorem"]),
                expected: "typing.Literal[42]",
            },
            Case {
                label: "literal negative int",
                ty: literal(Literal::Int(-1)),
                ctx: ctx(&["lorem"]),
                expected: "typing.Literal[-1]",
            },
            Case {
                label: "literal string",
                ty: literal(Literal::String("draft".to_string())),
                ctx: ctx(&["lorem"]),
                expected: "typing.Literal[\"draft\"]",
            },
            Case {
                label: "literal escaped string",
                ty: literal(Literal::String("has \"quotes\"".to_string())),
                ctx: ctx(&["lorem"]),
                expected: "typing.Literal[\"has \\\"quotes\\\"\"]",
            },
            Case {
                label: "literal bool true",
                ty: literal(Literal::Bool(true)),
                ctx: ctx(&["lorem"]),
                expected: "typing.Literal[True]",
            },
            Case {
                label: "literal bool false",
                ty: literal(Literal::Bool(false)),
                ctx: ctx(&["lorem"]),
                expected: "typing.Literal[False]",
            },
            Case {
                label: "literal float fallback",
                ty: literal(Literal::Float("3.14".to_string())),
                ctx: ctx(&["lorem"]),
                expected: "typing.Any",
            },
            Case {
                label: "media image",
                ty: media(MediaKind::Image),
                ctx: ctx(&["lorem"]),
                expected: "baml.media.Image",
            },
            Case {
                label: "media audio",
                ty: media(MediaKind::Audio),
                ctx: ctx(&["lorem"]),
                expected: "baml.media.Audio",
            },
            Case {
                label: "media video",
                ty: media(MediaKind::Video),
                ctx: ctx(&["lorem"]),
                expected: "baml.media.Video",
            },
            Case {
                label: "media pdf",
                ty: media(MediaKind::Pdf),
                ctx: ctx(&["lorem"]),
                expected: "baml.media.Pdf",
            },
            Case {
                label: "media generic fallback",
                ty: media(MediaKind::Generic),
                ctx: ctx(&["lorem"]),
                expected: "typing.Any",
            },
            Case {
                label: "class same leaf root namespace",
                ty: class_ty(name("user", &["lorem"], "Resume"), vec![]),
                ctx: ctx(&["lorem"]),
                expected: "Resume",
            },
            Case {
                label: "class cross leaf root namespace",
                ty: class_ty(name("user", &["lorem"], "Resume"), vec![]),
                ctx: ctx(&["ipsum"]),
                expected: "lorem.Resume",
            },
            Case {
                label: "class same leaf root init",
                ty: class_ty(name("user", &[], "Foo"), vec![]),
                ctx: ctx(&[]),
                expected: "Foo",
            },
            Case {
                label: "class root init from namespaced leaf",
                ty: class_ty(name("user", &[], "Foo"), vec![]),
                ctx: ctx(&["lorem"]),
                expected: "Foo",
            },
            Case {
                label: "class vendor cross leaf",
                ty: class_ty(name("aws", &["s3"], "Bucket"), vec![]),
                ctx: ctx(&["lorem"]),
                expected: "vendor.aws.s3.Bucket",
            },
            Case {
                label: "class vendor same leaf",
                ty: class_ty(name("aws", &["s3"], "Bucket"), vec![]),
                ctx: ctx(&["vendor", "aws", "s3"]),
                expected: "Bucket",
            },
            Case {
                label: "class vendor other vendor leaf",
                ty: class_ty(name("aws", &["s3"], "Bucket"), vec![]),
                ctx: ctx(&["vendor", "aws", "ec2"]),
                expected: "vendor.aws.s3.Bucket",
            },
            Case {
                label: "class stdlib cross leaf",
                ty: class_ty(name("baml", &["http"], "Response"), vec![]),
                ctx: ctx(&["lorem"]),
                expected: "baml.http.Response",
            },
            Case {
                label: "class stdlib same leaf",
                ty: class_ty(name("baml", &["http"], "Response"), vec![]),
                ctx: ctx(&["baml", "http"]),
                expected: "Response",
            },
            Case {
                label: "enum same leaf",
                ty: enum_ty(name("user", &["ipsum"], "Sentiment")),
                ctx: ctx(&["ipsum"]),
                expected: "Sentiment",
            },
            Case {
                label: "enum cross leaf",
                ty: enum_ty(name("user", &["ipsum"], "Sentiment")),
                ctx: ctx(&["lorem"]),
                expected: "ipsum.Sentiment",
            },
            Case {
                label: "type alias same leaf",
                ty: alias_ty(name("user", &["util"], "StringList")),
                ctx: ctx(&["util"]),
                expected: "StringList",
            },
            Case {
                label: "type alias cross leaf",
                ty: alias_ty(name("user", &["util"], "StringList")),
                ctx: ctx(&["lorem"]),
                expected: "util.StringList",
            },
            Case {
                label: "optional string",
                ty: union(vec![Ty::String, Ty::Null]),
                ctx: ctx(&["lorem"]),
                expected: "typing.Optional[str]",
            },
            Case {
                label: "list int",
                ty: list(Box::new(Ty::Int)),
                ctx: ctx(&["lorem"]),
                expected: "typing.List[int]",
            },
            Case {
                label: "map string int",
                ty: Ty::Map {
                    key: Box::new(Ty::String),
                    value: Box::new(Ty::Int),
                },
                ctx: ctx(&["lorem"]),
                expected: "typing.Dict[str, int]",
            },
            Case {
                label: "map enum to class",
                ty: Ty::Map {
                    key: Box::new(enum_ty(name("user", &["ipsum"], "Sentiment"))),
                    value: Box::new(class_ty(name("user", &["lorem"], "Resume"), vec![])),
                },
                ctx: ctx(&["lorem"]),
                expected: "typing.Dict[ipsum.Sentiment, Resume]",
            },
            Case {
                label: "union int string",
                ty: union(vec![Ty::Int, Ty::String]),
                ctx: ctx(&["lorem"]),
                expected: "typing.Union[int, str]",
            },
            Case {
                label: "union int string bool",
                ty: union(vec![Ty::Int, Ty::String, Ty::Bool]),
                ctx: ctx(&["lorem"]),
                expected: "typing.Union[int, str, bool]",
            },
            Case {
                label: "optional list same leaf class",
                ty: union(vec![
                    list(Box::new(class_ty(
                        name("user", &["lorem"], "Resume"),
                        vec![],
                    ))),
                    Ty::Null,
                ]),
                ctx: ctx(&["lorem"]),
                expected: "typing.Optional[typing.List[Resume]]",
            },
            Case {
                label: "tuple int string",
                ty: Ty::Tuple(vec![Ty::Int, Ty::String].into()),
                ctx: ctx(&["lorem"]),
                expected: "typing.Tuple[int, str]",
            },
            Case {
                label: "one-tuple",
                ty: Ty::Tuple(vec![Ty::Bool].into()),
                ctx: ctx(&["lorem"]),
                expected: "typing.Tuple[bool]",
            },
            Case {
                label: "list of tuple with optional",
                ty: list(Box::new(Ty::Tuple(
                    vec![union(vec![Ty::String, Ty::Null]), list(Box::new(Ty::Int))].into(),
                ))),
                ctx: ctx(&["lorem"]),
                expected: "typing.List[typing.Tuple[typing.Optional[str], typing.List[int]]]",
            },
            Case {
                label: "list optional string",
                ty: list(Box::new(union(vec![Ty::String, Ty::Null]))),
                ctx: ctx(&["lorem"]),
                expected: "typing.List[typing.Optional[str]]",
            },
            Case {
                label: "map vendor list",
                ty: Ty::Map {
                    key: Box::new(Ty::String),
                    value: Box::new(list(Box::new(class_ty(
                        name("aws", &["s3"], "Bucket"),
                        vec![],
                    )))),
                },
                ctx: ctx(&["lorem"]),
                expected: "typing.Dict[str, typing.List[vendor.aws.s3.Bucket]]",
            },
            Case {
                label: "callable two params",
                ty: callable(
                    vec![callable_param(Ty::Int), callable_param(Ty::String)],
                    Box::new(Ty::Bool),
                ),
                ctx: ctx(&["lorem"]),
                expected: "typing.Callable[[int, str], typing.Union[bool, typing.Coroutine[typing.Any, typing.Any, bool]]]",
            },
            Case {
                label: "callable no params",
                ty: callable(vec![], Box::new(Ty::Null)),
                ctx: ctx(&["lorem"]),
                expected: "typing.Callable[[], typing.Union[None, typing.Coroutine[typing.Any, typing.Any, None]]]",
            },
            Case {
                label: "callable nested params",
                ty: callable(
                    vec![callable_param(list(Box::new(Ty::Int)))],
                    Box::new(union(vec![Ty::String, Ty::Null])),
                ),
                ctx: ctx(&["lorem"]),
                expected: "typing.Callable[[typing.List[int]], typing.Union[typing.Optional[str], typing.Coroutine[typing.Any, typing.Any, typing.Optional[str]]]]",
            },
            Case {
                label: "callable optional params",
                ty: callable(
                    vec![
                        callable_param(Ty::String),
                        optional_callable_param("limit", Ty::Int),
                    ],
                    Box::new(Ty::Bool),
                ),
                ctx: ctx(&["lorem"]),
                expected: "typing.Callable[..., typing.Union[bool, typing.Coroutine[typing.Any, typing.Any, bool]]]",
            },
            // A callable that BAML hands to a host callback returns its value.
            Case {
                label: "callable that takes a callable",
                ty: callable(
                    vec![callable_param(callable(
                        vec![callable_param(Ty::Int)],
                        Box::new(Ty::String),
                    ))],
                    Box::new(Ty::Bool),
                ),
                ctx: ctx(&["lorem"]),
                expected: "typing.Callable[[typing.Callable[[int], typing.Coroutine[typing.Any, typing.Any, str]]], typing.Union[bool, typing.Coroutine[typing.Any, typing.Any, bool]]]",
            },
            // A callable that a host callback returns is host-made too.
            Case {
                label: "callable that returns a callable",
                ty: callable(
                    vec![],
                    Box::new(callable(
                        vec![callable_param(Ty::Int)],
                        Box::new(Ty::String),
                    )),
                ),
                ctx: ctx(&["lorem"]),
                expected: "typing.Callable[[], typing.Union[typing.Callable[[int], typing.Union[str, typing.Coroutine[typing.Any, typing.Any, str]]], typing.Coroutine[typing.Any, typing.Any, typing.Callable[[int], typing.Union[str, typing.Coroutine[typing.Any, typing.Any, str]]]]]]",
            },
            Case {
                label: "list of callables",
                ty: list(Box::new(callable(
                    vec![callable_param(Ty::Int)],
                    Box::new(Ty::String),
                ))),
                ctx: ctx(&["lorem"]),
                expected: "typing.List[typing.Callable[[int], typing.Union[str, typing.Coroutine[typing.Any, typing.Any, str]]]]",
            },
            Case {
                label: "optional media",
                ty: union(vec![media(MediaKind::Image), Ty::Null]),
                ctx: ctx(&["lorem"]),
                expected: "typing.Optional[baml.media.Image]",
            },
            Case {
                label: "recursive alias self ref",
                ty: alias_ty(name("user", &["util"], "RecList")),
                ctx: ctx_with_self(&["util"], &["util"], "RecList"),
                expected: "\"RecList\"",
            },
            Case {
                label: "self-ref class no args",
                ty: class_ty(name("user", &["lorem"], "Node"), vec![]),
                ctx: ctx_with_self(&["lorem"], &["lorem"], "Node"),
                expected: "\"Node\"",
            },
            Case {
                label: "self-ref generic class wraps args inside quotes",
                ty: class_ty(name("user", &["lorem"], "Node"), vec![Ty::String]),
                ctx: ctx_with_self(&["lorem"], &["lorem"], "Node"),
                expected: "\"Node[str]\"",
            },
            Case {
                label: "self-ref generic class nested in list wraps args inside quotes",
                ty: list(Box::new(class_ty(
                    name("user", &["lorem"], "Node"),
                    vec![Ty::Int],
                ))),
                ctx: ctx_with_self(&["lorem"], &["lorem"], "Node"),
                expected: "typing.List[\"Node[int]\"]",
            },
            Case {
                label: "recursive alias inside list",
                ty: list(Box::new(alias_ty(name("user", &["util"], "RecList")))),
                ctx: ctx_with_self(&["util"], &["util"], "RecList"),
                expected: "typing.List[\"RecList\"]",
            },
            Case {
                label: "recursive alias inside union",
                ty: union(vec![
                    Ty::Int,
                    list(Box::new(alias_ty(name("user", &["util"], "RecList")))),
                ]),
                ctx: ctx_with_self(&["util"], &["util"], "RecList"),
                expected: "typing.Union[int, typing.List[\"RecList\"]]",
            },
            Case {
                label: "recursive alias leaves other refs unquoted under self_ref-only",
                ty: list(Box::new(class_ty(name("user", &["util"], "Other"), vec![]))),
                ctx: ctx_with_self(&["util"], &["util"], "RecList"),
                expected: "typing.List[Other]",
            },
            // 18c: real recursive-alias bodies set `defer_name_refs`,
            // which forces every named leaf to be a string forward-ref
            // — including same-leaf siblings, cross-leaf names, and
            // root-routed names. The RHS of `TypeAliasType(...)`
            // evaluates eagerly at module load and these names aren't
            // in scope then (hoisting + TYPE_CHECKING guards).
            Case {
                label: "recursive body quotes same-leaf sibling",
                ty: list(Box::new(class_ty(name("user", &["util"], "Other"), vec![]))),
                ctx: ctx_recursive_alias_body(&["util"], &["util"], "RecList"),
                expected: "typing.List[\"Other\"]",
            },
            Case {
                label: "recursive body quotes cross-leaf class as dotted forward-ref",
                ty: list(Box::new(class_ty(name("user", &["util"], "Bar"), vec![]))),
                ctx: ctx_recursive_alias_body(&["lorem"], &["lorem"], "RecList"),
                expected: "typing.List[\"util.Bar\"]",
            },
            Case {
                label: "recursive body quotes root-routed name",
                ty: class_ty(name("user", &[], "Foo"), vec![]),
                ctx: ctx_recursive_alias_body(&["lorem"], &["lorem"], "RecList"),
                expected: "\"Foo\"",
            },
            Case {
                label: "recursive body quotes cross-leaf enum",
                ty: enum_ty(name("user", &["ipsum"], "Sentiment")),
                ctx: ctx_recursive_alias_body(&["lorem"], &["lorem"], "RecList"),
                expected: "\"ipsum.Sentiment\"",
            },
            Case {
                label: "non recursive alias same leaf",
                ty: alias_ty(name("user", &["util"], "RecList")),
                ctx: ctx(&["util"]),
                expected: "RecList",
            },
            Case {
                label: "non recursive alias cross leaf",
                ty: alias_ty(name("user", &["util"], "RecList")),
                ctx: ctx(&["lorem"]),
                expected: "util.RecList",
            },
            Case {
                label: "optional stdlib class",
                ty: union(vec![
                    class_ty(name("baml", &["http"], "Response"), vec![]),
                    Ty::Null,
                ]),
                ctx: ctx(&["lorem"]),
                expected: "typing.Optional[baml.http.Response]",
            },
            Case {
                label: "list vendor class",
                ty: list(Box::new(class_ty(name("aws", &["s3"], "Bucket"), vec![]))),
                ctx: ctx(&["lorem"]),
                expected: "typing.List[vendor.aws.s3.Bucket]",
            },
            Case {
                label: "union across placements",
                ty: union(vec![
                    class_ty(name("user", &["lorem"], "Resume"), vec![]),
                    class_ty(name("aws", &["s3"], "Bucket"), vec![]),
                    class_ty(name("baml", &["http"], "Response"), vec![]),
                ]),
                ctx: ctx(&["lorem"]),
                expected: "typing.Union[Resume, vendor.aws.s3.Bucket, baml.http.Response]",
            },
            // Generics — `13a` §3.1, §3.2, §3.4.
            Case {
                label: "generic class same leaf concrete int",
                ty: class_ty(name("user", &["lorem"], "Box"), vec![Ty::Int]),
                ctx: ctx(&["lorem"]),
                expected: "Box[int]",
            },
            Case {
                label: "generic class cross leaf concrete int",
                ty: class_ty(name("user", &["lorem"], "Box"), vec![Ty::Int]),
                ctx: ctx(&["ipsum"]),
                expected: "lorem.Box[int]",
            },
            Case {
                label: "generic class with list arg",
                ty: class_ty(
                    name("user", &["lorem"], "Box"),
                    vec![list(Box::new(Ty::Int))],
                ),
                ctx: ctx(&["lorem"]),
                expected: "Box[typing.List[int]]",
            },
            Case {
                label: "generic class nested generic arg",
                ty: class_ty(
                    name("user", &["lorem"], "Box"),
                    vec![class_ty(name("user", &["lorem"], "Box"), vec![Ty::Int])],
                ),
                ctx: ctx(&["lorem"]),
                expected: "Box[Box[int]]",
            },
            Case {
                label: "generic class with typevar arg",
                ty: class_ty(
                    name("user", &["lorem"], "Box"),
                    vec![type_var(baml_base::Name::new("T"))],
                ),
                ctx: ctx(&["lorem"]),
                expected: "Box[T]",
            },
            Case {
                label: "bare typevar",
                ty: type_var(baml_base::Name::new("T")),
                ctx: ctx(&["lorem"]),
                expected: "T",
            },
            Case {
                label: "map with typevar key and value",
                ty: Ty::Map {
                    key: Box::new(Ty::String),
                    value: Box::new(type_var(baml_base::Name::new("V"))),
                },
                ctx: ctx(&["lorem"]),
                expected: "typing.Dict[str, V]",
            },
        ];

        for case in &cases {
            assert_ty(case);
        }
    }
}
