//! Typed declaration tags (`@Path(...)` and `@@Path(...)`).
//!
//! Resolves each tag attached to a `class`, class field, `enum`, or enum
//! variant against normal BAML type scope, verifies that the resolved class
//! implements the position's `//baml:in_class_only` interface (`reflect.ClassTag`,
//! `reflect.FieldTag`, `reflect.EnumTag`, or `reflect.VariantTag`), rejects
//! duplicate tag classes on the same item, verifies `build_tag` purity
//! (`Effect::None`), and validates + evaluates compile-time constant arguments
//! against `build_tag`'s signature.

use std::collections::HashSet;

use baml_base::{LangPackage, Literal, Name, SourceFile};
use baml_compiler2_ast::ast::{
    self, ArrayExprElement, Expr, ExprBody, ExprId, MapExprMember, TagAttr, TagExprs,
    TemplateSegment, TemplateTag, UnaryOp,
};
use baml_compiler2_hir::{
    contributions::Definition,
    file_package::file_package,
    item_data::{class_data, class_tags, enum_data, enum_tags},
    loc::{ClassLoc, EnumLoc},
    package::{lang_roots, path_head},
};
use baml_type::{
    DeclName, Freshness, LoweringTy, Ty,
    interned::{InferInterface, Ty as InternedTy},
};
use num_bigint::BigInt;
use rustc_hash::{FxHashMap, FxHashSet};
use text_size::TextRange;

use crate::{
    call_args::{CallArgIssue, CallParamSpec, match_call_args},
    diagnostics::TirTypeError,
    extern_loc::FunctionRef,
    facts::Facts,
    impls::resolve_impl,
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
}

impl TagPosition {
    const ALL: [Self; 4] = [Self::Class, Self::Field, Self::Enum, Self::Variant];

    /// Interface name inside the `reflect` package for this position.
    pub const fn interface_short_name(self) -> &'static str {
        match self {
            Self::Class => "ClassTag",
            Self::Field => "FieldTag",
            Self::Enum => "EnumTag",
            Self::Variant => "VariantTag",
        }
    }

    /// Qualified display name (`reflect.ClassTag`, ...).
    pub const fn interface_display_name(self) -> &'static str {
        match self {
            Self::Class => "reflect.ClassTag",
            Self::Field => "reflect.FieldTag",
            Self::Enum => "reflect.EnumTag",
            Self::Variant => "reflect.VariantTag",
        }
    }
}

/// A compile-time constant argument value passed to `build_tag(...)`.
#[derive(Debug, Clone, PartialEq)]
pub enum TagConstVal {
    Null,
    Bool(bool),
    Int(i64),
    Bigint(BigInt),
    Float(f64),
    String(String),
    EnumVariant {
        enum_name: DeclName,
        variant_idx: u32,
        variant_name: Name,
    },
    Array {
        elem_ty: Ty,
        elements: Vec<TagConstVal>,
    },
    Map {
        key_ty: Ty,
        val_ty: Ty,
        entries: Vec<(TagConstVal, TagConstVal)>,
    },
}

/// One validated typed tag attachment ready for MIR thunk synthesis and
/// compile-time consumers (`baml_sdkgen`, `json_attrs`, etc.).
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedTag<'db> {
    /// Concrete tag class (`DeclName`, e.g. `baml.json.Rename` or `proto.Field`).
    pub tag_class: DeclName,
    /// The `build_tag` method from `tag_class`'s `implements reflect.<Pos>Tag` block.
    pub build_tag: FunctionRef<'db>,
    /// One entry per parameter of `build_tag`, in parameter declaration order:
    /// `Some(val)` when explicitly passed at the tag site, `None` when omitted
    /// (callee evaluates its default via `Constant::OmittedArg`).
    pub param_args: Vec<Option<TagConstVal>>,
    /// Source span of the `@Path(...)` or `@@Path(...)` attachment.
    pub span: TextRange,
}

impl<'db> ResolvedTag<'db> {
    /// Extracts a string argument by parameter name (if explicitly passed as a
    /// `String`).
    pub fn string_arg_by_name(
        &self,
        db: &'db dyn baml_compiler2_hir::Db,
        param_name: &str,
    ) -> Option<&str> {
        let sig = crate::callable::callable_signature(db, self.build_tag);
        let idx = sig
            .params
            .iter()
            .position(|p| p.name.as_ref().is_some_and(|n| n.as_str() == param_name))?;
        match self.param_args.get(idx)?.as_ref()? {
            TagConstVal::String(s) => Some(s.as_str()),
            _ => None,
        }
    }
}

/// Compiler-recognized stdlib tags extracted from a class's `@@` tags.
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

/// Compiler-recognized stdlib tags extracted from an enum's `@@` tags.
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
            out.alias = Some(tag.string_arg_by_name(db, "name").unwrap_or("").to_owned());
        } else if match_stdlib_tag(db, h, LangPackage::Sap, &[], "Description") {
            out.description = Some(tag.string_arg_by_name(db, "text").unwrap_or("").to_owned());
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
            out.alias = Some(tag.string_arg_by_name(db, "name").unwrap_or("").to_owned());
        } else if match_stdlib_tag(db, h, LangPackage::Sap, &[], "Description") {
            out.description = Some(tag.string_arg_by_name(db, "text").unwrap_or("").to_owned());
        } else if match_stdlib_tag(db, h, LangPackage::Sap, &[], "Skip") {
            out.skip = true;
        } else if match_stdlib_tag(db, h, LangPackage::Sap, &["stream"], "Done") {
            out.stream_done = true;
        } else if match_stdlib_tag(db, h, LangPackage::Sap, &["stream"], "MustExist") {
            out.must_exist = true;
        } else if match_stdlib_tag(db, h, LangPackage::Baml, &["json"], "Rename") {
            out.json_rename = Some(tag.string_arg_by_name(db, "key").unwrap_or("").to_owned());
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
            out.alias = Some(tag.string_arg_by_name(db, "name").unwrap_or("").to_owned());
        } else if match_stdlib_tag(db, h, LangPackage::Sap, &[], "Description") {
            out.description = Some(tag.string_arg_by_name(db, "text").unwrap_or("").to_owned());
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
            out.alias = Some(tag.string_arg_by_name(db, "name").unwrap_or("").to_owned());
        } else if match_stdlib_tag(db, h, LangPackage::Sap, &[], "Description") {
            out.description = Some(tag.string_arg_by_name(db, "text").unwrap_or("").to_owned());
        } else if match_stdlib_tag(db, h, LangPackage::Sap, &[], "Skip") {
            out.skip = true;
        } else if match_stdlib_tag(db, h, LangPackage::Baml, &["json"], "Rename") {
            out.json_rename = Some(tag.string_arg_by_name(db, "key").unwrap_or("").to_owned());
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
    pub diagnostics: Vec<(TextRange, TirTypeError)>,
}

// SAFETY: Owns all data; `'db` appears only inside Salsa `Loc` handles.
#[allow(unsafe_code)]
unsafe impl salsa::SalsaValue for CheckedEnumTags<'_> {}

/// Validate and resolve all typed `@` / `@@` tags on `class` and its fields.
#[salsa::tracked(returns(ref))]
pub fn checked_class_tags<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    class: ClassLoc<'db>,
) -> CheckedClassTags<'db> {
    let raw = class_tags(db, class);
    let data = class_data(db, class);
    let file = class.file(db);

    let mut out = CheckedClassTags {
        class_tags: Vec::new(),
        field_tags: Vec::with_capacity(raw.field_tags.len()),
        diagnostics: Vec::new(),
    };

    out.class_tags = check_tag_list(
        db,
        file,
        &raw.class_tags,
        &raw.exprs,
        TagPosition::Class,
        None,
        &mut out.diagnostics,
    );

    for (idx, field_raw_tags) in raw.field_tags.iter().enumerate() {
        let member_name = data.fields.get(idx).map(|f| f.name.clone());
        let resolved = check_tag_list(
            db,
            file,
            field_raw_tags,
            &raw.exprs,
            TagPosition::Field,
            member_name.as_ref(),
            &mut out.diagnostics,
        );
        out.field_tags.push(resolved);
    }

    out
}

/// Validate and resolve all typed `@` / `@@` tags on `enm` and its variants.
#[salsa::tracked(returns(ref))]
pub fn checked_enum_tags<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    enm: EnumLoc<'db>,
) -> CheckedEnumTags<'db> {
    let raw = enum_tags(db, enm);
    let data = enum_data(db, enm);
    let file = enm.file(db);

    let mut out = CheckedEnumTags {
        enum_tags: Vec::new(),
        variant_tags: Vec::with_capacity(raw.variant_tags.len()),
        diagnostics: Vec::new(),
    };

    out.enum_tags = check_tag_list(
        db,
        file,
        &raw.enum_tags,
        &raw.exprs,
        TagPosition::Enum,
        None,
        &mut out.diagnostics,
    );

    for (idx, var_raw_tags) in raw.variant_tags.iter().enumerate() {
        let member_name = data.variants.get(idx).map(|v| v.name.clone());
        let resolved = check_tag_list(
            db,
            file,
            var_raw_tags,
            &raw.exprs,
            TagPosition::Variant,
            member_name.as_ref(),
            &mut out.diagnostics,
        );
        out.variant_tags.push(resolved);
    }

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

fn check_tag_list<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    file: SourceFile,
    raw_tags: &[TagAttr],
    exprs: &TagExprs,
    position: TagPosition,
    member: Option<&Name>,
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

        // Purity check: delegate to `effects::callable_is_pure` (single
        // whole-program purity solver for `effects.rs`).
        let root = file_package(db, file).root;
        if !crate::effects::callable_is_pure(db, root, build_tag) {
            diagnostics.push((
                tag.path_span,
                TirTypeError::TagBuildNotPure {
                    tag: tag_class.clone(),
                },
            ));
        }

        // Typecheck call arguments against `build_tag`'s signature using the
        // same call-argument matcher as `infer.rs`, and evaluate every
        // supplied argument as a compile-time constant.
        let sig = crate::callable::callable_signature(db, build_tag);
        let Some(param_args) =
            check_and_eval_tag_args(db, file, &ctx, tag, exprs, &sig.params, diagnostics)
        else {
            continue;
        };

        resolved.push(ResolvedTag {
            tag_class,
            build_tag,
            param_args,
            span: tag.span,
        });
    }

    resolved
}

fn check_and_eval_tag_args(
    db: &dyn baml_compiler2_hir::Db,
    file: SourceFile,
    ctx: &LowerCtx<'_>,
    tag: &TagAttr,
    exprs: &TagExprs,
    params: &[baml_type::FunctionParamTy],
    diagnostics: &mut Vec<(TextRange, TirTypeError)>,
) -> Option<Vec<Option<TagConstVal>>> {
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

    let facts = Facts::judging(db, FxHashMap::default());
    let mut param_args = Vec::with_capacity(params.len());

    for (idx, param) in params.iter().enumerate() {
        let Some(expr_id) = match_result.slots[idx] else {
            param_args.push(None);
            continue;
        };
        let arg_span = exprs.source_map.expr_span(expr_id);
        let mut const_stack = HashSet::new();
        match eval_tag_const_expr(
            db,
            file,
            ctx,
            exprs,
            expr_id,
            Some(&param.ty),
            &mut const_stack,
        ) {
            Ok((val, val_ty)) => {
                if !baml_type::normalize::is_subtype(&val_ty, &param.ty, &facts) {
                    diagnostics.push((
                        arg_span,
                        TirTypeError::TypeMismatch {
                            expected: param.ty.clone(),
                            got: val_ty,
                        },
                    ));
                    has_arg_error = true;
                    param_args.push(None);
                } else {
                    param_args.push(Some(val));
                }
            }
            Err(err) => {
                let (err_span, err) = *err;
                diagnostics.push((err_span, err));
                has_arg_error = true;
                param_args.push(None);
            }
        }
    }

    (!has_arg_error).then_some(param_args)
}

type TagEvalErr = Box<(TextRange, TirTypeError)>;

fn eval_tag_const_expr(
    db: &dyn baml_compiler2_hir::Db,
    file: SourceFile,
    ctx: &LowerCtx<'_>,
    exprs: &TagExprs,
    expr_id: ExprId,
    expected: Option<&Ty>,
    const_stack: &mut HashSet<DeclName>,
) -> Result<(TagConstVal, Ty), TagEvalErr> {
    let span = exprs.source_map.expr_span(expr_id);
    match &exprs.exprs.exprs[expr_id] {
        Expr::Null => Ok((TagConstVal::Null, Ty::Null)),
        Expr::Literal(lit) => match lit {
            ast::Literal::Bool(b) => Ok((
                TagConstVal::Bool(*b),
                Ty::Literal(Literal::Bool(*b), Freshness::Fresh),
            )),
            ast::Literal::Int(i) => Ok((
                TagConstVal::Int(*i),
                Ty::Literal(Literal::Int(*i), Freshness::Fresh),
            )),
            ast::Literal::Bigint(bi) => Ok((
                TagConstVal::Bigint(bi.clone()),
                Ty::Literal(Literal::Bigint(bi.clone()), Freshness::Fresh),
            )),
            ast::Literal::Float(s) => {
                let parsed = s
                    .parse::<f64>()
                    .map_err(|_| Box::new((span, TirTypeError::TagArgNotConstant)))?;
                Ok((TagConstVal::Float(parsed), Ty::Float))
            }
            ast::Literal::String(s) => Ok((
                TagConstVal::String(s.clone()),
                Ty::Literal(Literal::String(s.clone()), Freshness::Fresh),
            )),
        },
        Expr::Unary {
            op: UnaryOp::Neg,
            expr,
        } => match &exprs.exprs.exprs[*expr] {
            Expr::Literal(ast::Literal::Int(i)) => {
                let neg = i
                    .checked_neg()
                    .ok_or_else(|| Box::new((span, TirTypeError::TagArgNotConstant)))?;
                Ok((
                    TagConstVal::Int(neg),
                    Ty::Literal(Literal::Int(neg), Freshness::Fresh),
                ))
            }
            Expr::Literal(ast::Literal::Bigint(bi)) => {
                let neg = -bi;
                Ok((
                    TagConstVal::Bigint(neg.clone()),
                    Ty::Literal(Literal::Bigint(neg), Freshness::Fresh),
                ))
            }
            Expr::Literal(ast::Literal::Float(s)) => {
                let parsed = s
                    .parse::<f64>()
                    .map_err(|_| Box::new((span, TirTypeError::TagArgNotConstant)))?;
                Ok((TagConstVal::Float(-parsed), Ty::Float))
            }
            _ => Err(Box::new((span, TirTypeError::TagArgNotConstant))),
        },
        Expr::Template {
            tag: TemplateTag::Default { .. },
            segments,
        } => {
            // Pure backtick string with zero interpolations is a compile-time string constant.
            let mut out = String::new();
            for seg in segments {
                match seg {
                    TemplateSegment::Text(text) => out.push_str(text),
                    _ => return Err(Box::new((span, TirTypeError::TagArgNotConstant))),
                }
            }
            Ok((
                TagConstVal::String(out.clone()),
                Ty::Literal(Literal::String(out), Freshness::Fresh),
            ))
        }
        Expr::Path(path) => resolve_const_path(db, file, ctx, path, span, const_stack),
        Expr::MemberAccess { base, member } => {
            let mut segments = Vec::new();
            if collect_member_path(&exprs.exprs, *base, &mut segments) {
                segments.push(member.clone());
                resolve_const_path(db, file, ctx, &segments, span, const_stack)
            } else {
                Err(Box::new((span, TirTypeError::TagArgNotConstant)))
            }
        }
        Expr::Array { elements } => {
            let facts = Facts::judging(db, FxHashMap::default());
            let expected_elem = expected.and_then(|ty| expected_list_elem(&facts, ty));
            let mut vals = Vec::with_capacity(elements.len());
            let mut elem_tys = Vec::with_capacity(elements.len());
            for elem in elements {
                let ArrayExprElement::Item(item_id) = elem else {
                    return Err(Box::new((span, TirTypeError::TagArgNotConstant)));
                };
                let (val, ty) = eval_tag_const_expr(
                    db,
                    file,
                    ctx,
                    exprs,
                    *item_id,
                    expected_elem.as_ref(),
                    const_stack,
                )?;
                vals.push(val);
                elem_tys.push(ty);
            }
            let elem_ty = if let Some(exp) = expected_elem.as_ref() {
                if elem_tys
                    .iter()
                    .all(|t| baml_type::normalize::is_subtype(t, exp, &facts))
                {
                    exp.clone()
                } else {
                    join_const_tys(&elem_tys)
                }
            } else if elem_tys.is_empty() {
                Ty::Never
            } else {
                join_const_tys(&elem_tys)
            };
            let arr_ty = Ty::List(Box::new(elem_ty.clone()));
            Ok((
                TagConstVal::Array {
                    elem_ty,
                    elements: vals,
                },
                arr_ty,
            ))
        }
        Expr::Map { members } => {
            let facts = Facts::judging(db, FxHashMap::default());
            let expected_kv = expected.and_then(|ty| expected_map_kv(&facts, ty));
            let mut entries = Vec::with_capacity(members.len());
            let mut key_tys = Vec::with_capacity(members.len());
            let mut val_tys = Vec::with_capacity(members.len());
            for member in members {
                let MapExprMember::Entry(entry) = member else {
                    return Err(Box::new((span, TirTypeError::TagArgNotConstant)));
                };
                let (k_val, k_ty) = eval_tag_const_expr(
                    db,
                    file,
                    ctx,
                    exprs,
                    entry.key,
                    expected_kv.as_ref().map(|(k, _)| k),
                    const_stack,
                )?;
                let (v_val, v_ty) = eval_tag_const_expr(
                    db,
                    file,
                    ctx,
                    exprs,
                    entry.value,
                    expected_kv.as_ref().map(|(_, v)| v),
                    const_stack,
                )?;
                entries.push((k_val, v_val));
                key_tys.push(k_ty);
                val_tys.push(v_ty);
            }
            let key_ty = if let Some((exp_k, _)) = expected_kv.as_ref()
                && key_tys
                    .iter()
                    .all(|t| baml_type::normalize::is_subtype(t, exp_k, &facts))
            {
                exp_k.clone()
            } else if key_tys.is_empty() {
                Ty::String
            } else {
                join_const_tys(&key_tys)
            };
            let val_ty = if let Some((_, exp_v)) = expected_kv.as_ref()
                && val_tys
                    .iter()
                    .all(|t| baml_type::normalize::is_subtype(t, exp_v, &facts))
            {
                exp_v.clone()
            } else if val_tys.is_empty() {
                Ty::Never
            } else {
                join_const_tys(&val_tys)
            };
            let map_ty = Ty::Map {
                key: Box::new(key_ty.clone()),
                value: Box::new(val_ty.clone()),
            };
            Ok((
                TagConstVal::Map {
                    key_ty,
                    val_ty,
                    entries,
                },
                map_ty,
            ))
        }
        _ => Err(Box::new((span, TirTypeError::TagArgNotConstant))),
    }
}

/// Select the unique `Ty::List` element type from `ty` (expanding alias heads
/// and searching union arms such as `Labels | bool`, matching ordinary argument
/// inference in `infer.rs`). Unions with multiple distinct list arms remain
/// unresolved (`None`).
fn expected_list_elem(facts: &Facts<'_>, ty: &Ty) -> Option<Ty> {
    fn collect(facts: &Facts<'_>, ty: &Ty, found: &mut Option<Ty>, depth: usize) -> bool {
        if depth == 0 {
            return true;
        }
        match facts.unfold_alias(ty.clone(), 64) {
            Ty::List(elem) => match found {
                Some(prev) if prev != elem.as_ref() => false,
                _ => {
                    *found = Some(*elem);
                    true
                }
            },
            Ty::Union(members) => members.iter().all(|m| collect(facts, m, found, depth - 1)),
            _ => true,
        }
    }
    let mut found = None;
    collect(facts, ty, &mut found, 16)
        .then_some(found)
        .flatten()
}

/// Select the unique `Ty::Map` key/value types from `ty` (expanding alias heads
/// and searching union arms such as `Meta | bool`, matching ordinary argument
/// inference in `infer.rs`). Unions with multiple distinct map arms remain
/// unresolved (`None`).
fn expected_map_kv(facts: &Facts<'_>, ty: &Ty) -> Option<(Ty, Ty)> {
    fn collect(facts: &Facts<'_>, ty: &Ty, found: &mut Option<(Ty, Ty)>, depth: usize) -> bool {
        if depth == 0 {
            return true;
        }
        match facts.unfold_alias(ty.clone(), 64) {
            Ty::Map { key, value } => {
                let pair = (*key, *value);
                match found {
                    Some(prev) if *prev != pair => false,
                    _ => {
                        *found = Some(pair);
                        true
                    }
                }
            }
            Ty::Union(members) => members.iter().all(|m| collect(facts, m, found, depth - 1)),
            _ => true,
        }
    }
    let mut found = None;
    collect(facts, ty, &mut found, 16)
        .then_some(found)
        .flatten()
}

fn collect_member_path(body: &ExprBody, expr_id: ExprId, out: &mut Vec<Name>) -> bool {
    match &body.exprs[expr_id] {
        Expr::Path(path) => {
            out.extend(path.iter().cloned());
            true
        }
        Expr::MemberAccess { base, member } if collect_member_path(body, *base, out) => {
            out.push(member.clone());
            true
        }
        _ => false,
    }
}

fn resolve_const_path(
    db: &dyn baml_compiler2_hir::Db,
    file: SourceFile,
    ctx: &LowerCtx<'_>,
    segments: &[Name],
    span: TextRange,
    _const_stack: &mut HashSet<DeclName>,
) -> Result<(TagConstVal, Ty), TagEvalErr> {
    // Check enum variant: `<EnumPath>.<Variant>`
    if segments.len() >= 2 {
        let (variant_name, enum_segments) = segments.split_last().expect("len >= 2");
        let pkg = file_package(db, file);
        let head = path_head(db, pkg.root, &pkg.namespace_path, enum_segments);
        if let LoweringTy::Enum(enum_name) = ctx.lower_type_path(head, enum_segments) {
            if let Some(variant_idx) = lookup_enum_variant_index(db, &enum_name, variant_name) {
                let ty = Ty::EnumVariant(enum_name.clone(), variant_name.clone());
                return Ok((
                    TagConstVal::EnumVariant {
                        enum_name,
                        variant_idx,
                        variant_name: variant_name.clone(),
                    },
                    ty,
                ));
            }
        }
    }
    Err(Box::new((span, TirTypeError::TagArgNotConstant)))
}

fn lookup_enum_variant_index(
    db: &dyn baml_compiler2_hir::Db,
    enum_name: &DeclName,
    variant_name: &Name,
) -> Option<u32> {
    match crate::facts::definition_of(db, enum_name) {
        Some(Definition::Enum(loc)) => enum_data(db, loc)
            .variants
            .iter()
            .position(|v| v.name == *variant_name)
            .and_then(|i| u32::try_from(i).ok()),
        _ => match mounted_type_row(db, enum_name) {
            Some(ExportedType::Enum { variants, .. }) => variants
                .iter()
                .position(|v| v == variant_name)
                .and_then(|i| u32::try_from(i).ok()),
            _ => None,
        },
    }
}

fn join_const_tys(tys: &[Ty]) -> Ty {
    match tys {
        [] => Ty::Never,
        [one] => one.clone(),
        many => Ty::Union(many.to_vec().into()),
    }
}
