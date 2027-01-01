//! Typed declaration tags (`@Path(...)`).
//!
//! Resolves each tag attached to a `class`, class field, `enum`, enum
//! variant, or function against normal BAML type scope, verifies that the
//! resolved class implements the position's `//baml:in_class_only` interface
//! (`reflect.ClassTag`, `reflect.FieldTag`, `reflect.EnumTag`,
//! `reflect.VariantTag`, or `reflect.FunctionTag`), rejects
//! duplicate tag classes on the same item, and matches call arguments against
//! `build_tag`'s signature. Expression type-checking and compile-time constant
//! validation run through the standard `infer_body` pipeline on `BodyOwnerId::ClassTags` /
//! `BodyOwnerId::EnumTags` / `BodyOwnerId::FunctionTags`, and MIR lowering uses `LoweringContext::lower_expr`.

use baml_base::{LangPackage, Name};
use baml_compiler2_ast::{
    BodyNode, Expr, ExprBody, ExprId, Literal, ObjectExprMember, TagAttr, TagExprs,
    TemplateSegment, TemplateTag, UnaryOp,
};
use baml_compiler2_hir::{
    body::{self, BodyOwnerId},
    item_data::{class_data, class_tags, enum_data, enum_tags, function_tags},
    loc::{ClassLoc, DeclRef, EnumLoc, FunctionLoc, LetLoc},
    package::lang_roots,
};
use baml_type::{
    DeclName, FunctionParamTy, LoweringTy, Ty,
    interned::{InferInterface, Ty as InternedTy},
};
use rustc_hash::{FxHashMap, FxHashSet};
use text_size::TextRange;

use crate::{
    call_args::{CallParamSpec, MatchedCallArgs, match_call_args},
    diagnostics::TirTypeError,
    extern_loc::FunctionRef,
    impls::{ResolvedImpl, resolve_impl},
    infer::{InferenceResult, MemberResolution, infer_body},
    layout::{class_generic_params, class_ref_of},
    lower::{LowerCtx, lower_ctx_for_file},
    package_interface::ExportedType,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TagPosition {
    Class,
    Field,
    Enum,
    Variant,
    Function,
}

impl TagPosition {
    const ALL: [Self; 5] = [
        Self::Class,
        Self::Field,
        Self::Enum,
        Self::Variant,
        Self::Function,
    ];

    pub const fn interface_short_name(self) -> &'static str {
        match self {
            Self::Class => "ClassTag",
            Self::Field => "FieldTag",
            Self::Enum => "EnumTag",
            Self::Variant => "VariantTag",
            Self::Function => "FunctionTag",
        }
    }

    pub const fn interface_display_name(self) -> &'static str {
        match self {
            Self::Class => "reflect.ClassTag",
            Self::Field => "reflect.FieldTag",
            Self::Enum => "reflect.EnumTag",
            Self::Variant => "reflect.VariantTag",
            Self::Function => "reflect.FunctionTag",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedTag<'db> {
    /// Owning tag arena (`BodyOwnerId::ClassTags`, `BodyOwnerId::EnumTags`, or
    /// `BodyOwnerId::FunctionTags`).
    pub owner: BodyOwnerId<'db>,
    pub tag_class: DeclName,
    pub build_tag: FunctionRef<'db>,
    /// One entry per parameter of `build_tag`, in parameter declaration order:
    /// `Some(expr_id)` when explicitly passed at the tag site (pointing into
    /// `owner`'s `TagExprs` arena), `None` when omitted (callee evaluates its
    /// default via `Constant::OmittedArg`).
    pub param_args: Vec<Option<ExprId>>,
    pub span: TextRange,
}

impl<'db> ResolvedTag<'db> {
    /// Extracts a static string argument by parameter name when passed as a
    /// string literal, pure backtick template, or module-level `const` binding
    /// (including field projections on `const` objects) resolving to one.
    ///
    /// When the parameter was omitted at the tag site (defaulted stdlib tag
    /// parameter), returns `Some(String::new())`. Returns `None` if an explicit
    /// expression cannot be statically resolved to a string constant.
    pub fn string_arg_by_name(
        &self,
        db: &'db dyn baml_compiler2_hir::Db,
        param_name: &str,
    ) -> Option<String> {
        let sig = crate::callable::callable_signature(db, self.build_tag);
        let idx = sig
            .params
            .iter()
            .position(|p| p.name.as_ref().is_some_and(|n| n.as_str() == param_name))?;
        let Some(expr_id) = *self.param_args.get(idx)? else {
            return Some(String::new());
        };
        let (owner, expr) =
            resolve_static_const_expr(db, self.owner, expr_id, &mut FxHashSet::default())?;
        let expr_body = body::body(db, owner)?;
        match &expr_body.exprs[expr] {
            Expr::Literal(Literal::String(s)) => Some(s.clone()),
            Expr::Template {
                tag: TemplateTag::Default { .. },
                segments,
            } => segments
                .iter()
                .map(|segment| match segment {
                    TemplateSegment::Text(text) => Some(text.as_str()),
                    _ => None,
                })
                .collect(),
            _ => None,
        }
    }

    /// Extracts an optional static string argument by parameter name.
    /// Returns `None` when the parameter is omitted or explicitly `null`.
    pub fn opt_string_arg_by_name(
        &self,
        db: &'db dyn baml_compiler2_hir::Db,
        param_name: &str,
    ) -> Option<String> {
        let sig = crate::callable::callable_signature(db, self.build_tag);
        let idx = sig
            .params
            .iter()
            .position(|p| p.name.as_ref().is_some_and(|n| n.as_str() == param_name))?;
        let expr_id = (*self.param_args.get(idx)?)?;
        let (owner, expr) =
            resolve_static_const_expr(db, self.owner, expr_id, &mut FxHashSet::default())?;
        let expr_body = body::body(db, owner)?;
        match &expr_body.exprs[expr] {
            Expr::Null => None,
            Expr::Literal(Literal::String(s)) => Some(s.clone()),
            Expr::Template {
                tag: TemplateTag::Default { .. },
                segments,
            } => segments
                .iter()
                .map(|segment| match segment {
                    TemplateSegment::Text(text) => Some(text.as_str()),
                    _ => None,
                })
                .collect(),
            _ => None,
        }
    }

    /// Extracts an optional static boolean argument by parameter name.
    /// Returns `None` when the parameter is omitted or explicitly `null`.
    pub fn opt_bool_arg_by_name(
        &self,
        db: &'db dyn baml_compiler2_hir::Db,
        param_name: &str,
    ) -> Option<bool> {
        let sig = crate::callable::callable_signature(db, self.build_tag);
        let idx = sig
            .params
            .iter()
            .position(|p| p.name.as_ref().is_some_and(|n| n.as_str() == param_name))?;
        let expr_id = (*self.param_args.get(idx)?)?;
        eval_static_bool_expr(db, self.owner, expr_id, &mut FxHashSet::default())
    }
}

fn eval_static_bool_expr<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    owner: BodyOwnerId<'db>,
    expr_id: ExprId,
    visited_lets: &mut FxHashSet<LetLoc<'db>>,
) -> Option<bool> {
    let (resolved_owner, resolved_expr) =
        resolve_static_const_expr(db, owner, expr_id, visited_lets)?;
    let expr_body = body::body(db, resolved_owner)?;
    match &expr_body.exprs[resolved_expr] {
        Expr::Literal(Literal::Bool(b)) => Some(*b),
        Expr::Unary {
            op: UnaryOp::Not,
            expr,
        } => Some(!eval_static_bool_expr(
            db,
            resolved_owner,
            *expr,
            visited_lets,
        )?),
        Expr::Block {
            stmts,
            tail_expr: Some(tail),
        } if stmts.is_empty() => eval_static_bool_expr(db, resolved_owner, *tail, visited_lets),
        _ => None,
    }
}

/// True for stdlib tags consumed strictly at compile/bridge-build time (e.g.
/// `@baml.bridge.Export`), so MIR lowering omits runtime `reflect` thunks.
pub fn is_compile_time_only_tag<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    tag: &ResolvedTag<'db>,
) -> bool {
    let lang = lang_roots(db);
    let class = &tag.tag_class;
    let Some(package) = lang.package_of(class.root()) else {
        return false;
    };
    let namespace: Vec<&str> = class.namespace().iter().map(Name::as_str).collect();
    matches!(
        (package, namespace.as_slice(), class.name().as_str()),
        (LangPackage::Baml, ["bridge"], "Export")
    )
}

fn parse_bridge_rename_case(raw: &str) -> Option<baml_bcu::BridgeRenameCase> {
    match raw {
        "camelCase" => Some(baml_bcu::BridgeRenameCase::CamelCase),
        "PascalCase" => Some(baml_bcu::BridgeRenameCase::PascalCase),
        "snake_case" => Some(baml_bcu::BridgeRenameCase::SnakeCase),
        _ => None,
    }
}

/// Follow empty single-tail blocks, module-level `const` bindings, and field
/// projections on `const` object literals to the underlying constant expression.
///
/// `visited_lets` holds the bindings being followed. One failure fails the
/// whole resolution, so an early return leaves its binding in the set.
fn resolve_static_const_expr<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    owner: BodyOwnerId<'db>,
    expr_id: ExprId,
    visited_lets: &mut FxHashSet<LetLoc<'db>>,
) -> Option<(BodyOwnerId<'db>, ExprId)> {
    let expr_body = body::body(db, owner)?;
    match &expr_body.exprs[expr_id] {
        Expr::Block {
            stmts,
            tail_expr: Some(inner),
        } if stmts.is_empty() => resolve_static_const_expr(db, owner, *inner, visited_lets),
        Expr::Path(path) => {
            let base = &infer_body(db, owner).path_resolutions.get(&expr_id)?.base;
            let DeclRef::Source(let_loc) = base.global()? else {
                return None;
            };
            if !visited_lets.insert(let_loc) {
                return None;
            }
            let let_owner = BodyOwnerId::Let(let_loc);
            let root_expr = body::body(db, let_owner)?.root_expr?;
            let mut value = resolve_static_const_expr(db, let_owner, root_expr, visited_lets)?;
            for segment in &path[base.written_segments()..] {
                value = resolve_object_field(db, value, segment, visited_lets)?;
            }
            visited_lets.remove(&let_loc);
            Some(value)
        }
        Expr::MemberAccess { base, member } => {
            let base = resolve_static_const_expr(db, owner, *base, visited_lets)?;
            resolve_object_field(db, base, member, visited_lets)
        }
        _ => Some((owner, expr_id)),
    }
}

/// Resolve a field projection `.field_name` against a statically resolved
/// `Expr::Object` literal. Later members override earlier ones, and a spread
/// overrides every field of the class, so the field is the last one written
/// after the last spread, or else that spread's.
fn resolve_object_field<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    (owner, object): (BodyOwnerId<'db>, ExprId),
    field_name: &Name,
    visited_lets: &mut FxHashSet<LetLoc<'db>>,
) -> Option<(BodyOwnerId<'db>, ExprId)> {
    let Expr::Object { members, .. } = &body::body(db, owner)?.exprs[object] else {
        return None;
    };
    members.iter().rev().find_map(|member| match member {
        ObjectExprMember::Field(field) => (field.name == *field_name)
            .then(|| resolve_static_const_expr(db, owner, field.value, visited_lets)),
        ObjectExprMember::Spread(spread) => Some(
            resolve_static_const_expr(db, owner, *spread, visited_lets)
                .and_then(|base| resolve_object_field(db, base, field_name, visited_lets)),
        ),
    })?
}

/// The compiler-recognized stdlib tags among one item's `@` tags. A tag the
/// item's position does not take is never there to be read
/// ([`TirTypeError::TagWrongPosition`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools)]
pub struct StdlibTags {
    pub alias: Option<String>,
    pub description: Option<String>,
    pub skip: bool,
    pub stream_done: bool,
    pub must_exist: bool,
    pub json_rename: Option<String>,
    pub json_flatten: bool,
    pub json_fallback: bool,
    pub json_omit_nulls: bool,
    pub redact: bool,
    pub bridge_export: Option<baml_bcu::BridgeExportAttrs>,
}

/// Extract the compiler-recognized stdlib tags attached to one item.
pub fn stdlib_tags<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    tags: &[ResolvedTag<'db>],
) -> StdlibTags {
    let lang = lang_roots(db);
    let mut out = StdlibTags::default();
    for tag in tags {
        let class = &tag.tag_class;
        let Some(package) = lang.package_of(class.root()) else {
            continue;
        };
        let namespace: Vec<&str> = class.namespace().iter().map(Name::as_str).collect();
        match (package, namespace.as_slice(), class.name().as_str()) {
            (LangPackage::Sap, [], "Alias") => out.alias = tag.string_arg_by_name(db, "name"),
            (LangPackage::Sap, [], "Description") => {
                out.description = tag.string_arg_by_name(db, "text");
            }
            (LangPackage::Sap, [], "Skip") => out.skip = true,
            (LangPackage::Sap, ["stream"], "Done") => out.stream_done = true,
            (LangPackage::Sap, ["stream"], "MustExist") => out.must_exist = true,
            (LangPackage::Baml, ["json"], "Rename") => {
                out.json_rename = tag.string_arg_by_name(db, "key");
            }
            (LangPackage::Baml, ["json"], "Flatten") => out.json_flatten = true,
            (LangPackage::Baml, ["json"], "Fallback") => out.json_fallback = true,
            (LangPackage::Baml, ["json"], "OmitNulls") => out.json_omit_nulls = true,
            (LangPackage::Trace, [], "Redact") => out.redact = true,
            (LangPackage::Baml, ["bridge"], "Export") => {
                out.bridge_export = Some(baml_bcu::BridgeExportAttrs {
                    fields: tag.opt_bool_arg_by_name(db, "fields"),
                    visible: tag.opt_bool_arg_by_name(db, "visible"),
                    name: tag.opt_string_arg_by_name(db, "name"),
                    rename: tag
                        .opt_string_arg_by_name(db, "rename")
                        .as_deref()
                        .and_then(parse_bridge_rename_case),
                    rename_all: tag
                        .opt_string_arg_by_name(db, "rename_all")
                        .as_deref()
                        .and_then(parse_bridge_rename_case),
                });
            }
            _ => {}
        }
    }
    out
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct CheckedClassTags<'db> {
    pub class_tags: Vec<ResolvedTag<'db>>,
    pub field_tags: Vec<Vec<ResolvedTag<'db>>>,
    pub(crate) arg_checks: Vec<(ExprId, Ty)>,
    pub diagnostics: Vec<(TextRange, TirTypeError)>,
}

// SAFETY: Owns all data; `'db` appears only inside Salsa `Loc` handles.
#[allow(unsafe_code)]
unsafe impl salsa::SalsaValue for CheckedClassTags<'_> {}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct CheckedEnumTags<'db> {
    pub enum_tags: Vec<ResolvedTag<'db>>,
    pub variant_tags: Vec<Vec<ResolvedTag<'db>>>,
    pub(crate) arg_checks: Vec<(ExprId, Ty)>,
    pub diagnostics: Vec<(TextRange, TirTypeError)>,
}

// SAFETY: Owns all data; `'db` appears only inside Salsa `Loc` handles.
#[allow(unsafe_code)]
unsafe impl salsa::SalsaValue for CheckedEnumTags<'_> {}

#[salsa::tracked(returns(ref))]
pub fn checked_class_tags<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    class: ClassLoc<'db>,
) -> CheckedClassTags<'db> {
    let raw = class_tags(db, class);
    let mut checker = TagChecker::new(db, BodyOwnerId::ClassTags(class), &raw.exprs);
    let class_tags = checker.check_list(&raw.class_tags, TagPosition::Class, None);
    let field_tags = class_data(db, class)
        .fields
        .iter()
        .zip(&raw.field_tags)
        .map(|(field, tags)| checker.check_list(tags, TagPosition::Field, Some(&field.name)))
        .collect();
    CheckedClassTags {
        class_tags,
        field_tags,
        arg_checks: checker.arg_checks,
        diagnostics: checker.diagnostics,
    }
}

#[salsa::tracked(returns(ref))]
pub fn checked_enum_tags<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    enm: EnumLoc<'db>,
) -> CheckedEnumTags<'db> {
    let raw = enum_tags(db, enm);
    let mut checker = TagChecker::new(db, BodyOwnerId::EnumTags(enm), &raw.exprs);
    let enum_tags = checker.check_list(&raw.enum_tags, TagPosition::Enum, None);
    let variant_tags = enum_data(db, enm)
        .variants
        .iter()
        .zip(&raw.variant_tags)
        .map(|(variant, tags)| checker.check_list(tags, TagPosition::Variant, Some(&variant.name)))
        .collect();
    CheckedEnumTags {
        enum_tags,
        variant_tags,
        arg_checks: checker.arg_checks,
        diagnostics: checker.diagnostics,
    }
}

/// All validated typed tags on a function, plus any tag diagnostics.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct CheckedFunctionTags<'db> {
    pub tags: Vec<ResolvedTag<'db>>,
    /// Tag argument expressions paired with their expected `build_tag`
    /// parameter type, consumed by `infer_body(BodyOwnerId::FunctionTags)`.
    pub(crate) arg_checks: Vec<(ExprId, Ty)>,
    pub diagnostics: Vec<(TextRange, TirTypeError)>,
}

// SAFETY: Owns all data; `'db` appears only inside Salsa `Loc` handles.
#[allow(unsafe_code)]
unsafe impl salsa::SalsaValue for CheckedFunctionTags<'_> {}

/// Validate and resolve all typed `@` tags on `function`.
#[salsa::tracked(returns(ref))]
pub fn checked_function_tags<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    function: FunctionLoc<'db>,
) -> CheckedFunctionTags<'db> {
    let raw = function_tags(db, function);
    let mut checker = TagChecker::new(db, BodyOwnerId::FunctionTags(function), &raw.exprs);
    let tags = checker.check_list(&raw.tags, TagPosition::Function, None);
    CheckedFunctionTags {
        tags,
        arg_checks: checker.arg_checks,
        diagnostics: checker.diagnostics,
    }
}

/// The impl by which non-generic class `head` is a tag for `position`. `None`
/// as well in a database without the stdlib's `reflect` package.
fn tag_impl<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    head: &DeclName,
    position: TagPosition,
) -> Option<ResolvedImpl<'db>> {
    let interface = DeclName::in_root(
        lang_roots(db).get(LangPackage::Reflect)?,
        Vec::new(),
        Name::new(position.interface_short_name()),
    );
    resolve_impl(
        db,
        &InternedTy::from_plain(&Ty::Class(head.clone(), Box::new([]))),
        &InferInterface::new(interface, Box::new([]), Box::new([])),
    )
}

fn class_is_generic(db: &dyn baml_compiler2_hir::Db, head: &DeclName) -> bool {
    class_ref_of(db, head).is_some_and(|class| !class_generic_params(db, class).is_empty())
}

pub fn class_implements_tag(
    db: &dyn baml_compiler2_hir::Db,
    head: &DeclName,
    position: TagPosition,
) -> bool {
    !class_is_generic(db, head) && tag_impl(db, head, position).is_some()
}

pub fn mounted_tag_classes(
    db: &dyn baml_compiler2_hir::Db,
    root: baml_base::SourceRoot,
    position: TagPosition,
) -> Vec<(Vec<Name>, Name)> {
    let Some(iface) = crate::package_interface::mounted_interface(db, root) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (ns_path, ns_types) in &iface.types {
        if ns_path
            .iter()
            .any(|seg| seg.as_str() == "internal" || seg.as_str().starts_with('_'))
        {
            continue;
        }
        for (name, exported) in ns_types {
            if !matches!(exported, ExportedType::Class { .. }) || name.as_str().starts_with('_') {
                continue;
            }
            let head = DeclName::in_root(root, ns_path.clone(), name.clone());
            if class_implements_tag(db, &head, position) {
                out.push((ns_path.clone(), name.clone()));
            }
        }
    }
    out
}

fn resolve_tag_class(
    db: &dyn baml_compiler2_hir::Db,
    ctx: &LowerCtx<'_>,
    tag: &TagAttr,
) -> Result<DeclName, Box<TirTypeError>> {
    let path = tag.dotted_name();
    if tag.path.is_empty() {
        return Err(Box::new(TirTypeError::UnknownTag { path }));
    }
    Err(Box::new(
        match ctx.lower_type_path(ctx.path_head(&tag.path), &tag.path) {
            LoweringTy::Class(class, _) if class_is_generic(db, &class) => {
                TirTypeError::TagGenericClassNotAllowed { tag: class }
            }
            LoweringTy::Class(class, _) => return Ok(class),
            // The type `unknown` is one of the types that are no class.
            LoweringTy::Error | LoweringTy::Unknown if path != "unknown" => {
                TirTypeError::UnknownTag { path }
            }
            _ => TirTypeError::TagNotAClass { path },
        },
    ))
}

/// Checks the tag lists of one declaration, whose argument expressions share
/// one arena.
struct TagChecker<'a, 'db> {
    db: &'db dyn baml_compiler2_hir::Db,
    owner: BodyOwnerId<'db>,
    exprs: &'a TagExprs,
    arg_checks: Vec<(ExprId, Ty)>,
    diagnostics: Vec<(TextRange, TirTypeError)>,
}

impl<'a, 'db> TagChecker<'a, 'db> {
    fn new(
        db: &'db dyn baml_compiler2_hir::Db,
        owner: BodyOwnerId<'db>,
        exprs: &'a TagExprs,
    ) -> Self {
        Self {
            db,
            owner,
            exprs,
            arg_checks: Vec::new(),
            diagnostics: Vec::new(),
        }
    }

    /// The valid tags among the ones written on one item: the declaration
    /// itself, or its field or variant `member`.
    fn check_list(
        &mut self,
        raw_tags: &[TagAttr],
        position: TagPosition,
        member: Option<&Name>,
    ) -> Vec<ResolvedTag<'db>> {
        if raw_tags.is_empty() {
            return Vec::new();
        }
        let db = self.db;
        let ctx = lower_ctx_for_file(db, self.owner.file(db));
        let mut resolved = Vec::new();
        let mut seen: FxHashSet<DeclName> = FxHashSet::default();

        for tag in raw_tags {
            let tag_class = match resolve_tag_class(db, &ctx, tag) {
                Ok(class) => class,
                Err(error) => {
                    self.diagnostics.push((tag.path_span, *error));
                    continue;
                }
            };

            if !seen.insert(tag_class.clone()) {
                self.diagnostics.push((
                    tag.span,
                    TirTypeError::DuplicateTag {
                        tag: tag_class,
                        member: member.cloned(),
                    },
                ));
                continue;
            }

            let Some(position_impl) = tag_impl(db, &tag_class, position) else {
                // Without the stdlib's `reflect` package (a minimal test
                // database) there is no position to be wrong about.
                if lang_roots(db).get(LangPackage::Reflect).is_some() {
                    let implemented = TagPosition::ALL
                        .into_iter()
                        .filter(|&other| tag_impl(db, &tag_class, other).is_some())
                        .map(TagPosition::interface_display_name)
                        .collect();
                    self.diagnostics.push((
                        tag.path_span,
                        TirTypeError::TagWrongPosition {
                            tag: tag_class,
                            required: position.interface_display_name(),
                            implemented,
                        },
                    ));
                }
                continue;
            };

            let Some(build_tag) = position_impl.provided_method(db, &Name::new("build_tag")) else {
                // Missing required method is already reported by interface impl checking.
                continue;
            };

            let signature = crate::callable::callable_signature(db, build_tag);
            if let Some(param_args) = self.match_args(tag, &signature.params) {
                resolved.push(ResolvedTag {
                    owner: self.owner,
                    tag_class,
                    build_tag,
                    param_args,
                    span: tag.span,
                });
            }
        }

        resolved
    }

    /// Match `tag`'s arguments against `build_tag`'s `params` with the matcher
    /// every call uses. The type and constant checks of the arguments run in
    /// `infer_body` for `owner`, from `arg_checks`.
    fn match_args(
        &mut self,
        tag: &TagAttr,
        params: &[FunctionParamTy],
    ) -> Option<Vec<Option<ExprId>>> {
        let param_specs: Vec<CallParamSpec<'_>> = params
            .iter()
            .map(|param| CallParamSpec {
                name: param.name.as_ref(),
                mode: param.mode,
            })
            .collect();
        let MatchedCallArgs {
            slots,
            arity_issues,
            form_issues,
            ..
        } = match_call_args(&tag.args, &param_specs);
        let matched = arity_issues.is_empty() && form_issues.is_empty();

        for issue in arity_issues.into_iter().chain(form_issues) {
            let (arg, error) = issue.into_error();
            let span = arg.map_or(tag.span, |arg| self.arg_span(tag, arg));
            self.diagnostics.push((span, error));
        }

        for (slot, param) in slots.iter().zip(params) {
            if let Some(expr) = slot {
                self.arg_checks.push((*expr, param.ty.clone()));
            }
        }

        matched.then_some(slots)
    }

    /// Where a mistake in how `arg` is passed shows: its label, or the
    /// argument when it has none.
    fn arg_span(&self, tag: &TagAttr, arg: ExprId) -> TextRange {
        tag.label_spans
            .iter()
            .find(|(labeled, _)| *labeled == arg)
            .map_or_else(|| self.exprs.source_map.expr_span(arg), |(_, span)| *span)
    }
}

/// Compile-time constant gate for typed-tag argument expressions.
///
/// Accepts literals, unary negation/not, pure backtick templates, module-level
/// `const` bindings whose initializers are themselves compile-time constants
/// (including field accesses on `const` objects), enum variants, arrays, maps,
/// parenthesized / empty-block expressions, tuples, and class literals composed
/// of constants.
///
/// Expressions that already recorded an inference error sentinel (or
/// `Expr::Missing`) return `true` so we do not stack a secondary
/// `TagArgNotConstant` on top of an unresolved-name or syntax error.
pub(crate) fn is_const_tag_expr<'db, T>(
    db: &'db dyn baml_compiler2_hir::Db,
    body: &ExprBody,
    expr_id: ExprId,
    inference: &InferenceResult<'db, T>,
    is_error_ty: impl Copy + Fn(&T) -> bool,
) -> bool {
    ConstCheck {
        db,
        lets: FxHashMap::default(),
    }
    .is_const(body, inference, is_error_ty, expr_id)
}

struct ConstCheck<'db> {
    db: &'db dyn baml_compiler2_hir::Db,
    /// Each `const` binding reached so far, and whether it is a compile-time
    /// constant: `false` while its own initializer is being checked, since one
    /// that reads itself is not.
    lets: FxHashMap<LetLoc<'db>, bool>,
}

impl<'db> ConstCheck<'db> {
    fn is_const<T>(
        &mut self,
        body: &ExprBody,
        inference: &InferenceResult<'db, T>,
        is_error_ty: impl Copy + Fn(&T) -> bool,
        expr_id: ExprId,
    ) -> bool {
        if inference
            .type_of_expr
            .get(&expr_id)
            .is_some_and(is_error_ty)
        {
            return true;
        }

        let member = inference.member_resolutions.get(&expr_id);
        // Everything that gets past this match is constant when its parts are.
        match &body.exprs[expr_id] {
            Expr::Null | Expr::Literal(_) | Expr::ByteStringLiteral(_) | Expr::Missing => {
                return true;
            }
            Expr::Template {
                tag: TemplateTag::Default { .. },
                segments,
            } => {
                return segments
                    .iter()
                    .all(|segment| matches!(segment, TemplateSegment::Text(_)));
            }
            Expr::Path(_) => {
                let Some((path, global)) = inference
                    .path_resolutions
                    .get(&expr_id)
                    .and_then(|path| Some((path, path.base.global()?)))
                else {
                    return matches!(member, Some(MemberResolution::Variant { .. }));
                };
                let only_fields = path.members.iter().all(|member| {
                    matches!(
                        member.resolution,
                        Some(MemberResolution::Field { .. }) | None
                    )
                });
                return match global {
                    DeclRef::Source(let_loc) => only_fields && self.is_const_let(let_loc),
                    DeclRef::External(_) => false,
                };
            }
            Expr::MemberAccess { .. } => match member {
                Some(MemberResolution::Variant { .. }) => return true,
                Some(MemberResolution::Field { .. }) => {}
                _ => return false,
            },
            Expr::Unary {
                op: UnaryOp::Neg | UnaryOp::Not,
                ..
            }
            | Expr::Array { .. }
            | Expr::Tuple { .. }
            | Expr::Map { .. }
            | Expr::Object { .. } => {}
            Expr::Block {
                stmts,
                tail_expr: Some(_),
            } if stmts.is_empty() => {}
            _ => return false,
        }

        let mut parts = Vec::new();
        body.expr_children(expr_id, &mut parts);
        parts.into_iter().all(|part| match part {
            BodyNode::Expr(part) => self.is_const(body, inference, is_error_ty, part),
            BodyNode::Stmt(_) => false,
        })
    }

    fn is_const_let(&mut self, let_loc: LetLoc<'db>) -> bool {
        if let Some(&is_const) = self.lets.get(&let_loc) {
            return is_const;
        }
        self.lets.insert(let_loc, false);
        let owner = BodyOwnerId::Let(let_loc);
        let is_const = body::body(self.db, owner).is_some_and(|body| {
            body.root_expr.is_some_and(|root| {
                let inference = infer_body(self.db, owner);
                self.is_const(body, inference, baml_type::contains_error, root)
            })
        });
        self.lets.insert(let_loc, is_const);
        is_const
    }
}
