//! Typed declaration tags (`@Path(...)`).
//!
//! Resolves each tag attached to a `class`, class field, `enum`, enum
//! variant, or function against normal BAML type scope, verifies that the
//! resolved class implements the position's `//baml:in_class_only` interface
//! (`reflect.ClassTag`, `reflect.FieldTag`, `reflect.EnumTag`,
//! `reflect.VariantTag`, or `reflect.FunctionTag`), rejects
//! duplicate tag classes on the same item, and matches call arguments against
//! `build_tag`'s signature. Expression type-checking and compile-time constant
//! validation run
//! through the standard `infer_body` pipeline on `BodyOwnerId::ClassTags` /
//! `BodyOwnerId::EnumTags` / `BodyOwnerId::FunctionTags`, and MIR lowering uses `LoweringContext::lower_expr`.

use baml_base::{LangPackage, Name, SourceFile};
use baml_compiler2_ast::ast::{
    self, ArrayExprElement, Expr, ExprBody, ExprId, MapExprMember, TagAttr, TagExprs,
    TemplateSegment, TemplateTag, UnaryOp,
};
use baml_compiler2_hir::{
    body::{BodyOwnerId, LetBody},
    contributions::Definition,
    file_package::file_package,
    item_data::{class_data, class_tags, enum_data, enum_tags, function_tags},
    loc::{ClassLoc, DeclRef, EnumLoc, FunctionLoc, LetLoc},
    package::{lang_roots, path_head},
};
use baml_type::{
    DeclName, LoweringTy, Ty,
    interned::{InferInterface, Ty as InternedTy},
};
use rustc_hash::FxHashSet;
use text_size::TextRange;

use crate::{
    call_args::{CallArgIssue, CallParamSpec, match_call_args},
    diagnostics::TirTypeError,
    extern_loc::FunctionRef,
    impls::resolve_impl,
    infer::{InferenceResult, MemberResolution},
    lower::{LowerCtx, lower_ctx_for_file},
    package_interface::{ExportedType, mounted_type_row},
};

/// Which declaration slot a tag is attached to.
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

    /// Interface name inside the `reflect` package for this position.
    pub const fn interface_short_name(self) -> &'static str {
        match self {
            Self::Class => "ClassTag",
            Self::Field => "FieldTag",
            Self::Enum => "EnumTag",
            Self::Variant => "VariantTag",
            Self::Function => "FunctionTag",
        }
    }

    /// Qualified display name (`reflect.ClassTag`, ...).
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

/// One validated typed tag attachment ready for inference, MIR thunk synthesis,
/// and compile-time consumers (`baml_sdkgen`, `json_attrs`, etc.).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedTag<'db> {
    /// Owning tag arena (`BodyOwnerId::ClassTags`, `BodyOwnerId::EnumTags`, or
    /// `BodyOwnerId::FunctionTags`).
    pub owner: BodyOwnerId<'db>,
    /// Concrete tag class (`DeclName`, e.g. `baml.json.Rename` or `proto.Field`).
    pub tag_class: DeclName,
    /// The `build_tag` method from `tag_class`'s `implements reflect.<Pos>Tag` block.
    pub build_tag: FunctionRef<'db>,
    /// One entry per parameter of `build_tag`, in parameter declaration order:
    /// `Some(expr_id)` when explicitly passed at the tag site (pointing into
    /// `owner`'s `TagExprs` arena), `None` when omitted (callee evaluates its
    /// default via `Constant::OmittedArg`).
    pub param_args: Vec<Option<ExprId>>,
    /// Source span of the `@Path(...)` attachment.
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
        let mut visited = FxHashSet::default();
        extract_static_string_const(db, self.owner, expr_id, &mut visited)
    }
}

/// Follow empty single-tail blocks, module-level `const` bindings, and field
/// projections on `const` object literals to the underlying constant expression.
fn resolve_static_const_expr<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    owner: BodyOwnerId<'db>,
    expr_id: ExprId,
    visited_lets: &mut FxHashSet<LetLoc<'db>>,
) -> Option<(BodyOwnerId<'db>, ExprId)> {
    let owner_body = baml_compiler2_hir::body::body(db, owner);
    let expr_body = owner_body.expr_body()?;
    match &expr_body.exprs[expr_id] {
        Expr::Block {
            stmts,
            tail_expr: Some(inner),
        } if stmts.is_empty() => resolve_static_const_expr(db, owner, *inner, visited_lets),
        Expr::Path(path) => {
            let inference = crate::infer::infer_body(db, owner);
            let resolved_path = inference.path_resolutions.get(&expr_id)?;
            let DeclRef::Source(let_loc) = resolved_path.base.global()? else {
                return None;
            };
            if !visited_lets.insert(let_loc) {
                return None;
            }
            let resolved = (|| {
                let init_body = baml_compiler2_hir::body::let_body(db, let_loc);
                let LetBody::Expr(init_expr_body) = init_body.as_ref() else {
                    return None;
                };
                let root_expr = init_expr_body.root_expr?;
                let mut cur = resolve_static_const_expr(
                    db,
                    BodyOwnerId::Let(let_loc),
                    root_expr,
                    visited_lets,
                )?;
                for seg in &path[resolved_path.base.written_segments()..] {
                    cur = resolve_object_field(db, cur.0, cur.1, seg, visited_lets)?;
                }
                Some(cur)
            })();
            visited_lets.remove(&let_loc);
            resolved
        }
        Expr::MemberAccess { base, member } => {
            let (base_owner, base_expr) =
                resolve_static_const_expr(db, owner, *base, visited_lets)?;
            resolve_object_field(db, base_owner, base_expr, member, visited_lets)
        }
        _ => Some((owner, expr_id)),
    }
}

/// Resolve a field projection `.field_name` against a statically resolved
/// `Expr::Object` literal, honoring source position order across explicit
/// fields and spreads (later entries override earlier ones).
fn resolve_object_field<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    owner: BodyOwnerId<'db>,
    expr_id: ExprId,
    field_name: &Name,
    visited_lets: &mut FxHashSet<LetLoc<'db>>,
) -> Option<(BodyOwnerId<'db>, ExprId)> {
    enum Entry<'a> {
        Field(&'a Name, ExprId),
        Spread(ExprId),
    }

    let owner_body = baml_compiler2_hir::body::body(db, owner);
    let expr_body = owner_body.expr_body()?;
    let Expr::Object {
        fields, spreads, ..
    } = &expr_body.exprs[expr_id]
    else {
        return None;
    };

    let spread_positions: FxHashSet<usize> = spreads.iter().map(|s| s.position).collect();
    let mut entries: Vec<(usize, Entry<'_>)> = Vec::with_capacity(fields.len() + spreads.len());
    for spread in spreads {
        entries.push((spread.position, Entry::Spread(spread.expr)));
    }
    let mut pos = 0usize;
    for field in fields {
        while spread_positions.contains(&pos) {
            pos += 1;
        }
        entries.push((pos, Entry::Field(&field.name, field.value)));
        pos += 1;
    }
    entries.sort_by_key(|(pos, _)| *pos);

    for (_, entry) in entries.into_iter().rev() {
        match entry {
            Entry::Field(name, value) if *name == *field_name => {
                return resolve_static_const_expr(db, owner, value, visited_lets);
            }
            Entry::Field(_, _) => {}
            Entry::Spread(spread_expr_id) => {
                // A spread overrides every field of the class, so stop here
                // rather than falling back to an earlier shadowed entry.
                let (spread_owner, spread_expr) =
                    resolve_static_const_expr(db, owner, spread_expr_id, visited_lets)?;
                return resolve_object_field(
                    db,
                    spread_owner,
                    spread_expr,
                    field_name,
                    visited_lets,
                );
            }
        }
    }
    None
}

/// Resolve a compile-time string expression (`"..."`, pure `` `...` ``, or a
/// module-level `const` binding / `const` object field resolving to one) for
/// static tag consumers (`baml_sdkgen`, `baml.json` hints, etc.).
fn extract_static_string_const<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    owner: BodyOwnerId<'db>,
    expr_id: ExprId,
    visited_lets: &mut FxHashSet<LetLoc<'db>>,
) -> Option<String> {
    let (resolved_owner, resolved_expr) =
        resolve_static_const_expr(db, owner, expr_id, visited_lets)?;
    let owner_body = baml_compiler2_hir::body::body(db, resolved_owner);
    let expr_body = owner_body.expr_body()?;
    match &expr_body.exprs[resolved_expr] {
        Expr::Literal(ast::Literal::String(s)) => Some(s.clone()),
        Expr::Template {
            tag: TemplateTag::Default { .. },
            segments,
        } => {
            let mut out = String::new();
            for seg in segments {
                match seg {
                    TemplateSegment::Text(text) => out.push_str(text),
                    _ => return None,
                }
            }
            Some(out)
        }
        _ => None,
    }
}

/// Compiler-recognized stdlib tags extracted from a class's `@` tags.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StdlibClassTags {
    pub alias: Option<String>,
    pub description: Option<String>,
    pub json_omit_nulls: bool,
    pub stream_done: bool,
    pub redact: bool,
}

/// Compiler-recognized stdlib tags extracted from a class field's `@` tags.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools)]
pub struct StdlibFieldTags {
    pub alias: Option<String>,
    pub description: Option<String>,
    pub skip: bool,
    pub stream_done: bool,
    pub must_exist: bool,
    pub json_rename: Option<String>,
    pub json_flatten: bool,
    pub json_fallback: bool,
    pub redact: bool,
}

/// Compiler-recognized stdlib tags extracted from an enum's `@` tags.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StdlibEnumTags {
    pub alias: Option<String>,
    pub description: Option<String>,
}

/// Compiler-recognized stdlib tags extracted from an enum variant's `@` tags.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StdlibVariantTags {
    pub alias: Option<String>,
    pub description: Option<String>,
    pub skip: bool,
    pub json_rename: Option<String>,
}

fn match_stdlib_tag(
    db: &dyn baml_compiler2_hir::Db,
    head: &DeclName,
    pkg: LangPackage,
    ns: &[&str],
    name: &str,
) -> bool {
    let Some(root) = lang_roots(db).get(pkg) else {
        return false;
    };
    head.root() == root
        && head.name().as_str() == name
        && head.namespace().len() == ns.len()
        && head
            .namespace()
            .iter()
            .zip(ns)
            .all(|(actual, expected)| actual.as_str() == *expected)
}

/// Extract the compiler-recognized stdlib tags attached to a class.
pub fn stdlib_class_tags<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    tags: &[ResolvedTag<'db>],
) -> StdlibClassTags {
    let mut out = StdlibClassTags::default();
    for tag in tags {
        let h = &tag.tag_class;
        if match_stdlib_tag(db, h, LangPackage::Sap, &[], "Alias") {
            out.alias = tag.string_arg_by_name(db, "name");
        } else if match_stdlib_tag(db, h, LangPackage::Sap, &[], "Description") {
            out.description = tag.string_arg_by_name(db, "text");
        } else if match_stdlib_tag(db, h, LangPackage::Baml, &["json"], "OmitNulls") {
            out.json_omit_nulls = true;
        } else if match_stdlib_tag(db, h, LangPackage::Sap, &["stream"], "Done") {
            out.stream_done = true;
        } else if match_stdlib_tag(db, h, LangPackage::Trace, &[], "Redact") {
            out.redact = true;
        }
    }
    out
}

/// Extract the compiler-recognized stdlib tags attached to a class field.
pub fn stdlib_field_tags<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    tags: &[ResolvedTag<'db>],
) -> StdlibFieldTags {
    let mut out = StdlibFieldTags::default();
    for tag in tags {
        let h = &tag.tag_class;
        if match_stdlib_tag(db, h, LangPackage::Sap, &[], "Alias") {
            out.alias = tag.string_arg_by_name(db, "name");
        } else if match_stdlib_tag(db, h, LangPackage::Sap, &[], "Description") {
            out.description = tag.string_arg_by_name(db, "text");
        } else if match_stdlib_tag(db, h, LangPackage::Sap, &[], "Skip") {
            out.skip = true;
        } else if match_stdlib_tag(db, h, LangPackage::Sap, &["stream"], "Done") {
            out.stream_done = true;
        } else if match_stdlib_tag(db, h, LangPackage::Sap, &["stream"], "MustExist") {
            out.must_exist = true;
        } else if match_stdlib_tag(db, h, LangPackage::Baml, &["json"], "Rename") {
            out.json_rename = tag.string_arg_by_name(db, "key");
        } else if match_stdlib_tag(db, h, LangPackage::Baml, &["json"], "Flatten") {
            out.json_flatten = true;
        } else if match_stdlib_tag(db, h, LangPackage::Baml, &["json"], "Fallback") {
            out.json_fallback = true;
        } else if match_stdlib_tag(db, h, LangPackage::Trace, &[], "Redact") {
            out.redact = true;
        }
    }
    out
}

/// Extract the compiler-recognized stdlib tags attached to an enum.
pub fn stdlib_enum_tags<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    tags: &[ResolvedTag<'db>],
) -> StdlibEnumTags {
    let mut out = StdlibEnumTags::default();
    for tag in tags {
        let h = &tag.tag_class;
        if match_stdlib_tag(db, h, LangPackage::Sap, &[], "Alias") {
            out.alias = tag.string_arg_by_name(db, "name");
        } else if match_stdlib_tag(db, h, LangPackage::Sap, &[], "Description") {
            out.description = tag.string_arg_by_name(db, "text");
        }
    }
    out
}

/// Extract the compiler-recognized stdlib tags attached to an enum variant.
pub fn stdlib_variant_tags<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    tags: &[ResolvedTag<'db>],
) -> StdlibVariantTags {
    let mut out = StdlibVariantTags::default();
    for tag in tags {
        let h = &tag.tag_class;
        if match_stdlib_tag(db, h, LangPackage::Sap, &[], "Alias") {
            out.alias = tag.string_arg_by_name(db, "name");
        } else if match_stdlib_tag(db, h, LangPackage::Sap, &[], "Description") {
            out.description = tag.string_arg_by_name(db, "text");
        } else if match_stdlib_tag(db, h, LangPackage::Sap, &[], "Skip") {
            out.skip = true;
        } else if match_stdlib_tag(db, h, LangPackage::Baml, &["json"], "Rename") {
            out.json_rename = tag.string_arg_by_name(db, "key");
        }
    }
    out
}

/// All validated typed tags on a class and its fields, plus any tag diagnostics.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct CheckedClassTags<'db> {
    pub class_tags: Vec<ResolvedTag<'db>>,
    /// Parallel to `ClassData::fields`.
    pub field_tags: Vec<Vec<ResolvedTag<'db>>>,
    /// Tag argument expressions paired with their expected `build_tag`
    /// parameter type, consumed by `infer_body(BodyOwnerId::ClassTags)`.
    pub(crate) arg_checks: Vec<(ExprId, Option<Ty>)>,
    pub diagnostics: Vec<(TextRange, TirTypeError)>,
}

// SAFETY: Owns all data; `'db` appears only inside Salsa `Loc` handles.
#[allow(unsafe_code)]
unsafe impl salsa::SalsaValue for CheckedClassTags<'_> {}

/// All validated typed tags on an enum and its variants, plus any tag diagnostics.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct CheckedEnumTags<'db> {
    pub enum_tags: Vec<ResolvedTag<'db>>,
    /// Parallel to `EnumData::variants`.
    pub variant_tags: Vec<Vec<ResolvedTag<'db>>>,
    /// Tag argument expressions paired with their expected `build_tag`
    /// parameter type, consumed by `infer_body(BodyOwnerId::EnumTags)`.
    pub(crate) arg_checks: Vec<(ExprId, Option<Ty>)>,
    pub diagnostics: Vec<(TextRange, TirTypeError)>,
}

// SAFETY: Owns all data; `'db` appears only inside Salsa `Loc` handles.
#[allow(unsafe_code)]
unsafe impl salsa::SalsaValue for CheckedEnumTags<'_> {}

/// Validate and resolve all typed `@` tags on `class` and its fields.
#[salsa::tracked(returns(ref))]
pub fn checked_class_tags<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    class: ClassLoc<'db>,
) -> CheckedClassTags<'db> {
    let raw = class_tags(db, class);
    let data = class_data(db, class);
    let file = class.file(db);
    let owner = BodyOwnerId::ClassTags(class);

    let mut out = CheckedClassTags {
        class_tags: Vec::new(),
        field_tags: Vec::with_capacity(raw.field_tags.len()),
        arg_checks: Vec::new(),
        diagnostics: Vec::new(),
    };

    out.class_tags = check_tag_list(
        db,
        file,
        owner,
        &raw.class_tags,
        &raw.exprs,
        TagPosition::Class,
        None,
        &mut out.arg_checks,
        &mut out.diagnostics,
    );

    for (idx, field_raw_tags) in raw.field_tags.iter().enumerate() {
        let member_name = data.fields.get(idx).map(|f| f.name.clone());
        let resolved = check_tag_list(
            db,
            file,
            owner,
            field_raw_tags,
            &raw.exprs,
            TagPosition::Field,
            member_name.as_ref(),
            &mut out.arg_checks,
            &mut out.diagnostics,
        );
        out.field_tags.push(resolved);
    }

    out
}

/// Validate and resolve all typed `@` tags on `enm` and its variants.
#[salsa::tracked(returns(ref))]
pub fn checked_enum_tags<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    enm: EnumLoc<'db>,
) -> CheckedEnumTags<'db> {
    let raw = enum_tags(db, enm);
    let data = enum_data(db, enm);
    let file = enm.file(db);
    let owner = BodyOwnerId::EnumTags(enm);

    let mut out = CheckedEnumTags {
        enum_tags: Vec::new(),
        variant_tags: Vec::with_capacity(raw.variant_tags.len()),
        arg_checks: Vec::new(),
        diagnostics: Vec::new(),
    };

    out.enum_tags = check_tag_list(
        db,
        file,
        owner,
        &raw.enum_tags,
        &raw.exprs,
        TagPosition::Enum,
        None,
        &mut out.arg_checks,
        &mut out.diagnostics,
    );

    for (idx, var_raw_tags) in raw.variant_tags.iter().enumerate() {
        let member_name = data.variants.get(idx).map(|v| v.name.clone());
        let resolved = check_tag_list(
            db,
            file,
            owner,
            var_raw_tags,
            &raw.exprs,
            TagPosition::Variant,
            member_name.as_ref(),
            &mut out.arg_checks,
            &mut out.diagnostics,
        );
        out.variant_tags.push(resolved);
    }

    out
}

/// All validated typed tags on a function, plus any tag diagnostics.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct CheckedFunctionTags<'db> {
    pub tags: Vec<ResolvedTag<'db>>,
    /// Tag argument expressions paired with their expected `build_tag`
    /// parameter type, consumed by `infer_body(BodyOwnerId::FunctionTags)`.
    pub(crate) arg_checks: Vec<(ExprId, Option<Ty>)>,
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
    let mut out = CheckedFunctionTags::default();
    out.tags = check_tag_list(
        db,
        function.file(db),
        BodyOwnerId::FunctionTags(function),
        &raw.tags,
        &raw.exprs,
        TagPosition::Function,
        None,
        &mut out.arg_checks,
        &mut out.diagnostics,
    );
    out
}

fn reflect_tag_interface(
    db: &dyn baml_compiler2_hir::Db,
    position: TagPosition,
) -> Option<InferInterface> {
    let reflect_root = lang_roots(db).get(LangPackage::Reflect)?;
    let name = DeclName::in_root(
        reflect_root,
        Vec::new(),
        Name::new(position.interface_short_name()),
    );
    Some(InferInterface::new(name, Box::new([]), Box::new([])))
}

fn class_generic_param_count(db: &dyn baml_compiler2_hir::Db, head: &DeclName) -> usize {
    match crate::facts::definition_of(db, head) {
        Some(Definition::Class(loc)) => class_data(db, loc).generic_params.len(),
        _ => match mounted_type_row(db, head) {
            Some(ExportedType::Class { generic_params, .. }) => generic_params.len(),
            _ => 0,
        },
    }
}

/// Returns `true` if concrete (non-generic) class `head` implements the
/// `reflect.<Pos>Tag` interface for `position`.
pub fn class_implements_tag(
    db: &dyn baml_compiler2_hir::Db,
    head: &DeclName,
    position: TagPosition,
) -> bool {
    if class_generic_param_count(db, head) > 0 {
        return false;
    }
    let Some(required_iface) = reflect_tag_interface(db, position) else {
        return false;
    };
    let tag_ty = InternedTy::from_plain(&Ty::Class(head.clone(), Box::new([])));
    resolve_impl(db, &tag_ty, &required_iface).is_some()
}

/// Returns `(namespace, class_name)` for every public, non-generic class in a
/// mounted package interface `root` that implements `reflect.<position>Tag`.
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
            let ExportedType::Class { generic_params, .. } = exported else {
                continue;
            };
            if !generic_params.is_empty() || name.as_str().starts_with('_') {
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
    file: SourceFile,
    ctx: &LowerCtx<'_>,
    tag: &TagAttr,
) -> Result<DeclName, Box<TirTypeError>> {
    let dotted = tag.dotted_name();
    let Some(first) = tag.path.first() else {
        return Err(Box::new(TirTypeError::UnknownTag { path: dotted }));
    };
    let pkg = file_package(db, file);
    let head = path_head(db, pkg.root, &pkg.namespace_path, &tag.path);
    let lowered = ctx.lower_type_path(head, &tag.path);
    match lowered {
        LoweringTy::Class(class_head, _) => {
            if class_generic_param_count(db, &class_head) > 0 {
                return Err(Box::new(TirTypeError::TagGenericClassNotAllowed {
                    tag: class_head,
                }));
            }
            Ok(class_head)
        }
        LoweringTy::Error | LoweringTy::Unknown => {
            if first.as_str() == "unknown" && tag.path.len() == 1 {
                Err(Box::new(TirTypeError::TagNotAClass { path: dotted }))
            } else {
                Err(Box::new(TirTypeError::UnknownTag { path: dotted }))
            }
        }
        _ => Err(Box::new(TirTypeError::TagNotAClass { path: dotted })),
    }
}

#[allow(clippy::too_many_arguments)]
fn check_tag_list<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    file: SourceFile,
    owner: BodyOwnerId<'db>,
    raw_tags: &[TagAttr],
    exprs: &TagExprs,
    position: TagPosition,
    member: Option<&Name>,
    arg_checks: &mut Vec<(ExprId, Option<Ty>)>,
    diagnostics: &mut Vec<(TextRange, TirTypeError)>,
) -> Vec<ResolvedTag<'db>> {
    if raw_tags.is_empty() {
        return Vec::new();
    }
    let ctx = lower_ctx_for_file(db, file);
    let mut resolved = Vec::new();
    let mut seen: FxHashSet<DeclName> = FxHashSet::default();

    for tag in raw_tags {
        let tag_class = match resolve_tag_class(db, file, &ctx, tag) {
            Ok(cls) => cls,
            Err(err) => {
                diagnostics.push((tag.path_span, *err));
                continue;
            }
        };

        if !seen.insert(tag_class.clone()) {
            diagnostics.push((
                tag.span,
                TirTypeError::DuplicateTag {
                    tag: tag_class,
                    member: member.cloned(),
                },
            ));
            continue;
        }

        let Some(required_iface) = reflect_tag_interface(db, position) else {
            // Minimal test DB without stdlib `reflect` package loaded.
            continue;
        };
        let tag_ty = InternedTy::from_plain(&Ty::Class(tag_class.clone(), Box::new([])));
        let Some(resolved_impl) = resolve_impl(db, &tag_ty, &required_iface) else {
            let implemented: Vec<&'static str> = TagPosition::ALL
                .into_iter()
                .filter(|&pos| pos != position)
                .filter(|&pos| {
                    reflect_tag_interface(db, pos)
                        .is_some_and(|iface| resolve_impl(db, &tag_ty, &iface).is_some())
                })
                .map(TagPosition::interface_display_name)
                .collect();
            diagnostics.push((
                tag.path_span,
                TirTypeError::TagWrongPosition {
                    tag: tag_class,
                    required: position.interface_display_name(),
                    implemented,
                },
            ));
            continue;
        };

        let Some(build_tag) = resolved_impl.provided_method(db, &Name::new("build_tag")) else {
            // Missing required method is already reported by interface impl checking.
            continue;
        };

        // Match call arguments against `build_tag`'s signature using the same
        // call-argument matcher as `infer.rs`. Expression type-checking and
        // compile-time constant enforcement run in `infer_body` for `owner`.
        let sig = crate::callable::callable_signature(db, build_tag);
        let Some(param_args) = match_tag_args(tag, exprs, &sig.params, arg_checks, diagnostics)
        else {
            continue;
        };

        resolved.push(ResolvedTag {
            owner,
            tag_class,
            build_tag,
            param_args,
            span: tag.span,
        });
    }

    resolved
}

fn match_tag_args(
    tag: &TagAttr,
    exprs: &TagExprs,
    params: &[baml_type::FunctionParamTy],
    arg_checks: &mut Vec<(ExprId, Option<Ty>)>,
    diagnostics: &mut Vec<(TextRange, TirTypeError)>,
) -> Option<Vec<Option<ExprId>>> {
    let param_specs: Vec<CallParamSpec<'_>> = params
        .iter()
        .map(|p| CallParamSpec {
            name: p.name.as_ref(),
            mode: p.mode,
        })
        .collect();
    let match_result = match_call_args(&tag.args, &param_specs);
    let mut has_arg_error = false;

    let label_span_for = |expr_id: ExprId| -> Option<TextRange> {
        tag.label_spans
            .iter()
            .find(|(id, _)| *id == expr_id)
            .map(|(_, span)| *span)
    };

    for issue in &match_result.arity_issues {
        has_arg_error = true;
        match issue {
            CallArgIssue::ArgCountMismatch { expected, got } => {
                diagnostics.push((
                    tag.span,
                    TirTypeError::ArgumentCountMismatch {
                        expected: *expected,
                        got: *got,
                    },
                ));
            }
            CallArgIssue::MissingNamedArg { name } => {
                diagnostics.push((
                    tag.span,
                    TirTypeError::MissingRequiredArgument { name: name.clone() },
                ));
            }
            _ => {}
        }
    }
    for issue in &match_result.form_issues {
        has_arg_error = true;
        match issue {
            CallArgIssue::DuplicateNamedArg { expr, name, .. } => {
                let span =
                    label_span_for(*expr).unwrap_or_else(|| exprs.source_map.expr_span(*expr));
                diagnostics.push((
                    span,
                    TirTypeError::DuplicateNamedArgument { name: name.clone() },
                ));
            }
            CallArgIssue::PositionalAfterNamed { expr, .. } => {
                diagnostics.push((
                    exprs.source_map.expr_span(*expr),
                    TirTypeError::PositionalArgumentAfterNamed,
                ));
            }
            CallArgIssue::PositionalDefaultedArg { expr, name, .. } => {
                diagnostics.push((
                    exprs.source_map.expr_span(*expr),
                    TirTypeError::DefaultedParamPassedPositionally { name: name.clone() },
                ));
            }
            CallArgIssue::UnknownNamedArg { expr, name, .. } => {
                let span =
                    label_span_for(*expr).unwrap_or_else(|| exprs.source_map.expr_span(*expr));
                diagnostics.push((
                    span,
                    TirTypeError::UnknownNamedArgument { name: name.clone() },
                ));
            }
            _ => {}
        }
    }

    for (idx, param) in params.iter().enumerate() {
        if let Some(expr_id) = match_result.slots[idx] {
            arg_checks.push((expr_id, Some(param.ty.clone())));
        }
    }

    (!has_arg_error).then_some(match_result.slots)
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
    let mut active_lets = FxHashSet::default();
    let mut validated_lets = FxHashSet::default();
    is_const_tag_expr_inner(
        db,
        body,
        expr_id,
        inference,
        is_error_ty,
        &mut active_lets,
        &mut validated_lets,
    )
}

fn is_const_tag_expr_inner<'db, T>(
    db: &'db dyn baml_compiler2_hir::Db,
    body: &ExprBody,
    expr_id: ExprId,
    inference: &InferenceResult<'db, T>,
    is_error_ty: impl Copy + Fn(&T) -> bool,
    active_lets: &mut FxHashSet<LetLoc<'db>>,
    validated_lets: &mut FxHashSet<LetLoc<'db>>,
) -> bool {
    if inference
        .type_of_expr
        .get(&expr_id)
        .is_some_and(is_error_ty)
    {
        return true;
    }

    match &body.exprs[expr_id] {
        Expr::Null(_) | Expr::Literal(_) | Expr::ByteStringLiteral(_) | Expr::Missing => true,
        Expr::Unary {
            op: UnaryOp::Neg | UnaryOp::Not,
            expr,
        } => is_const_tag_expr_inner(
            db,
            body,
            *expr,
            inference,
            is_error_ty,
            active_lets,
            validated_lets,
        ),
        Expr::Template {
            tag: TemplateTag::Default { .. },
            segments,
        } => segments
            .iter()
            .all(|seg| matches!(seg, TemplateSegment::Text(_))),
        Expr::Path(_) => {
            if let Some(resolved) = inference.path_resolutions.get(&expr_id)
                && let Some(binding) = resolved.base.global()
            {
                let trailing_ok = resolved.members.iter().all(|member| {
                    matches!(
                        member.resolution,
                        Some(MemberResolution::Field { .. }) | None
                    )
                });
                if !trailing_ok {
                    return false;
                }
                let DeclRef::Source(let_loc) = binding else {
                    return false;
                };
                if validated_lets.contains(&let_loc) {
                    return true;
                }
                if !active_lets.insert(let_loc) {
                    return false;
                }
                let ok = (|| {
                    let init_body = baml_compiler2_hir::body::let_body(db, let_loc);
                    let LetBody::Expr(init_expr_body) = init_body.as_ref() else {
                        return false;
                    };
                    let Some(root_expr) = init_expr_body.root_expr else {
                        return false;
                    };
                    let let_inference = crate::infer::infer_body(db, BodyOwnerId::Let(let_loc));
                    is_const_tag_expr_inner(
                        db,
                        init_expr_body,
                        root_expr,
                        let_inference,
                        baml_type::contains_error,
                        active_lets,
                        validated_lets,
                    )
                })();
                active_lets.remove(&let_loc);
                if ok {
                    validated_lets.insert(let_loc);
                }
                ok
            } else {
                matches!(
                    inference.member_resolutions.get(&expr_id),
                    Some(MemberResolution::Variant { .. })
                )
            }
        }
        Expr::MemberAccess { base, .. } => match inference.member_resolutions.get(&expr_id) {
            Some(MemberResolution::Variant { .. }) => true,
            Some(MemberResolution::Field { .. }) => is_const_tag_expr_inner(
                db,
                body,
                *base,
                inference,
                is_error_ty,
                active_lets,
                validated_lets,
            ),
            _ => false,
        },
        Expr::Array { elements } => elements.iter().all(|elem| match elem {
            ArrayExprElement::Item(id) | ArrayExprElement::Spread(id) => is_const_tag_expr_inner(
                db,
                body,
                *id,
                inference,
                is_error_ty,
                active_lets,
                validated_lets,
            ),
        }),
        Expr::Tuple { elements } => elements.iter().all(|&id| {
            is_const_tag_expr_inner(
                db,
                body,
                id,
                inference,
                is_error_ty,
                active_lets,
                validated_lets,
            )
        }),
        Expr::Map { members } => members.iter().all(|member| match member {
            MapExprMember::Entry(entry) => {
                is_const_tag_expr_inner(
                    db,
                    body,
                    entry.key,
                    inference,
                    is_error_ty,
                    active_lets,
                    validated_lets,
                ) && is_const_tag_expr_inner(
                    db,
                    body,
                    entry.value,
                    inference,
                    is_error_ty,
                    active_lets,
                    validated_lets,
                )
            }
            MapExprMember::Spread(id) => is_const_tag_expr_inner(
                db,
                body,
                *id,
                inference,
                is_error_ty,
                active_lets,
                validated_lets,
            ),
        }),
        Expr::Object {
            fields, spreads, ..
        } => {
            fields.iter().all(|field| {
                is_const_tag_expr_inner(
                    db,
                    body,
                    field.value,
                    inference,
                    is_error_ty,
                    active_lets,
                    validated_lets,
                )
            }) && spreads.iter().all(|spread| {
                is_const_tag_expr_inner(
                    db,
                    body,
                    spread.expr,
                    inference,
                    is_error_ty,
                    active_lets,
                    validated_lets,
                )
            })
        }
        Expr::Block {
            stmts,
            tail_expr: Some(inner),
        } if stmts.is_empty() => is_const_tag_expr_inner(
            db,
            body,
            *inner,
            inference,
            is_error_ty,
            active_lets,
            validated_lets,
        ),
        _ => false,
    }
}
