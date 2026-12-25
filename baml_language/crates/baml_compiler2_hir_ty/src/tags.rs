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
    item_data::{class_data, class_source_map, class_tags, enum_data, enum_source_map, enum_tags},
    loc::{ClassLoc, DeclRef, EnumLoc},
    package::{lang_roots, path_head},
};
use baml_type::{
    DeclName, Freshness, FunctionParamMode, LoweringTy, Ty,
    interned::{InferInterface, Ty as InternedTy},
};
use num_bigint::BigInt;
use rustc_hash::{FxHashMap, FxHashSet};
use text_size::TextRange;

use crate::{
    diagnostics::TirTypeError,
    extern_loc::{FunctionRef, extern_function_row},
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

impl ResolvedTag<'_> {
    /// Extracts a string argument at parameter `index` (if explicitly passed as
    /// a `String`).
    pub fn string_arg(&self, index: usize) -> Option<&str> {
        match self.param_args.get(index)?.as_ref()? {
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
pub fn stdlib_class_tags(
    db: &dyn baml_compiler2_hir::Db,
    tags: &[ResolvedTag<'_>],
) -> StdlibClassTags {
    let mut out = StdlibClassTags::default();
    for tag in tags {
        let h = &tag.tag_class;
        if match_stdlib_tag(db, h, LangPackage::Sap, &[], "Alias") {
            out.alias = Some(tag.string_arg(0).unwrap_or("").to_owned());
        } else if match_stdlib_tag(db, h, LangPackage::Sap, &[], "Description") {
            out.description = Some(tag.string_arg(0).unwrap_or("").to_owned());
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
pub fn stdlib_field_tags(
    db: &dyn baml_compiler2_hir::Db,
    tags: &[ResolvedTag<'_>],
) -> StdlibFieldTags {
    let mut out = StdlibFieldTags::default();
    for tag in tags {
        let h = &tag.tag_class;
        if match_stdlib_tag(db, h, LangPackage::Sap, &[], "Alias") {
            out.alias = Some(tag.string_arg(0).unwrap_or("").to_owned());
        } else if match_stdlib_tag(db, h, LangPackage::Sap, &[], "Description") {
            out.description = Some(tag.string_arg(0).unwrap_or("").to_owned());
        } else if match_stdlib_tag(db, h, LangPackage::Sap, &[], "Skip") {
            out.skip = true;
        } else if match_stdlib_tag(db, h, LangPackage::Sap, &["stream"], "Done") {
            out.stream_done = true;
        } else if match_stdlib_tag(db, h, LangPackage::Sap, &["stream"], "MustExist") {
            out.must_exist = true;
        } else if match_stdlib_tag(db, h, LangPackage::Baml, &["json"], "Rename") {
            out.json_rename = Some(tag.string_arg(0).unwrap_or("").to_owned());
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
pub fn stdlib_enum_tags(
    db: &dyn baml_compiler2_hir::Db,
    tags: &[ResolvedTag<'_>],
) -> StdlibEnumTags {
    let mut out = StdlibEnumTags::default();
    for tag in tags {
        let h = &tag.tag_class;
        if match_stdlib_tag(db, h, LangPackage::Sap, &[], "Alias") {
            out.alias = Some(tag.string_arg(0).unwrap_or("").to_owned());
        } else if match_stdlib_tag(db, h, LangPackage::Sap, &[], "Description") {
            out.description = Some(tag.string_arg(0).unwrap_or("").to_owned());
        }
    }
    out
}

/// Extract the compiler-recognized stdlib tags attached to an enum variant.
pub fn stdlib_variant_tags(
    db: &dyn baml_compiler2_hir::Db,
    tags: &[ResolvedTag<'_>],
) -> StdlibVariantTags {
    let mut out = StdlibVariantTags::default();
    for tag in tags {
        let h = &tag.tag_class;
        if match_stdlib_tag(db, h, LangPackage::Sap, &[], "Alias") {
            out.alias = Some(tag.string_arg(0).unwrap_or("").to_owned());
        } else if match_stdlib_tag(db, h, LangPackage::Sap, &[], "Description") {
            out.description = Some(tag.string_arg(0).unwrap_or("").to_owned());
        } else if match_stdlib_tag(db, h, LangPackage::Sap, &[], "Skip") {
            out.skip = true;
        } else if match_stdlib_tag(db, h, LangPackage::Baml, &["json"], "Rename") {
            out.json_rename = Some(tag.string_arg(0).unwrap_or("").to_owned());
        }
    }
    out
}

struct SerializedMember<'a> {
    name: &'a Name,
    name_span: TextRange,
    alias: Option<&'a str>,
    skip: bool,
    json_rename: Option<&'a str>,
    has_json_key: bool,
}

fn check_member_keys(
    members: &[SerializedMember<'_>],
    is_enum: bool,
    diagnostics: &mut Vec<(TextRange, TirTypeError)>,
) {
    let schema = members
        .iter()
        .map(|m| (m.name, m.name_span, m.alias, m.skip));
    check_serialized_keys(schema, is_enum, diagnostics);
    if members.iter().any(|m| m.json_rename.is_some()) {
        for aliased in [false, true] {
            let json = members.iter().filter(|m| m.has_json_key).map(|m| {
                let key = m.json_rename.or(m.alias.filter(|_| aliased));
                (m.name, m.name_span, key, aliased && m.skip)
            });
            check_serialized_keys(json, is_enum, diagnostics);
        }
    }
}

fn check_serialized_keys<'a>(
    members: impl Iterator<Item = (&'a Name, TextRange, Option<&'a str>, bool)>,
    is_enum: bool,
    diagnostics: &mut Vec<(TextRange, TirTypeError)>,
) {
    let mut buckets: FxHashMap<String, Vec<(Name, TextRange)>> = FxHashMap::default();
    for (name, name_span, alias, skip) in members {
        if skip {
            continue;
        }
        let key = alias.map_or_else(|| name.as_str().to_string(), str::to_string);
        buckets
            .entry(key)
            .or_default()
            .push((name.clone(), name_span));
    }

    for (key, entries) in buckets {
        let distinct = entries.iter().any(|(name, _)| name != &entries[0].0);
        if entries.len() >= 2 && distinct {
            for &(_, span) in entries.iter().skip(1) {
                diagnostics.push((
                    span,
                    TirTypeError::DuplicateSerializedKey {
                        key: key.clone(),
                        is_enum,
                    },
                ));
            }
        }
    }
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

    let source_map = class_source_map(db, class);
    let field_stdlib: Vec<StdlibFieldTags> = out
        .field_tags
        .iter()
        .map(|tags| stdlib_field_tags(db, tags))
        .collect();
    let members: Vec<SerializedMember<'_>> = data
        .fields
        .iter()
        .enumerate()
        .filter_map(|(idx, field)| {
            let span = *source_map.field_name_spans.get(idx)?;
            let st = field_stdlib.get(idx)?;
            Some(SerializedMember {
                name: &field.name,
                name_span: span,
                alias: st.alias.as_deref(),
                skip: st.skip,
                json_rename: st.json_rename.as_deref(),
                has_json_key: !st.json_flatten && !st.json_fallback,
            })
        })
        .collect();
    check_member_keys(&members, false, &mut out.diagnostics);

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

    let source_map = enum_source_map(db, enm);
    let variant_stdlib: Vec<StdlibVariantTags> = out
        .variant_tags
        .iter()
        .map(|tags| stdlib_variant_tags(db, tags))
        .collect();
    let members: Vec<SerializedMember<'_>> = data
        .variants
        .iter()
        .enumerate()
        .filter_map(|(idx, variant)| {
            let span = *source_map.variant_name_spans.get(idx)?;
            let st = variant_stdlib.get(idx)?;
            Some(SerializedMember {
                name: &variant.name,
                name_span: span,
                alias: st.alias.as_deref(),
                skip: st.skip,
                json_rename: st.json_rename.as_deref(),
                has_json_key: true,
            })
        })
        .collect();
    check_member_keys(&members, true, &mut out.diagnostics);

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

        // Purity check: `build_tag` (and its parameter default expressions) must
        // have zero IO/Suspend effects (`EffectTags::NONE`) and no unresolved
        // opaque or indirect calls (`Hole::Top`, `Hole::Indirect`). Virtual
        // interface method calls (`Hole::InterfaceMethod`) are resolved against
        // the interface's default body and all visible implementations and
        // accepted only if every candidate body is proven pure.
        let root = file_package(db, file).root;
        let mut purity_ctx = TagPurityCtx::default();
        let is_pure = tag_callable_is_pure(db, root, build_tag, &mut purity_ctx);
        if !is_pure {
            diagnostics.push((
                tag.path_span,
                TirTypeError::TagBuildNotPure {
                    tag: tag_class.clone(),
                },
            ));
        }

        // Typecheck call arguments against `build_tag`'s signature and evaluate
        // every supplied argument as a compile-time constant.
        let sig = crate::callable::callable_signature(db, build_tag);
        let Some(param_args) = check_and_eval_tag_args(
            db,
            file,
            &ctx,
            &tag_class,
            tag,
            exprs,
            &sig.params,
            diagnostics,
        ) else {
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

#[allow(clippy::too_many_arguments)]
fn check_and_eval_tag_args(
    db: &dyn baml_compiler2_hir::Db,
    file: SourceFile,
    ctx: &LowerCtx<'_>,
    tag_class: &DeclName,
    tag: &TagAttr,
    exprs: &TagExprs,
    params: &[baml_type::FunctionParamTy],
    diagnostics: &mut Vec<(TextRange, TirTypeError)>,
) -> Option<Vec<Option<TagConstVal>>> {
    let mut bound_exprs: Vec<Option<(ExprId, TextRange)>> = vec![None; params.len()];
    let mut seen_named = false;
    let mut next_positional = 0usize;
    let mut has_arg_error = false;

    let label_span_for = |expr_id: ExprId| -> Option<TextRange> {
        tag.label_spans
            .iter()
            .find(|(id, _)| *id == expr_id)
            .map(|(_, span)| *span)
    };

    for arg in &tag.args {
        let arg_span = exprs.source_map.expr_span(arg.expr);
        if let Some(ref label) = arg.label {
            seen_named = true;
            let span = label_span_for(arg.expr).unwrap_or(arg_span);
            let Some(param_idx) = params
                .iter()
                .position(|p| p.name.as_ref().is_some_and(|n| n == label))
            else {
                diagnostics.push((
                    span,
                    TirTypeError::TagUnknownKeywordArg {
                        tag: tag_class.clone(),
                        arg: label.clone(),
                    },
                ));
                has_arg_error = true;
                continue;
            };
            if bound_exprs[param_idx].is_some() {
                diagnostics.push((
                    span,
                    TirTypeError::TagDuplicateKeywordArg {
                        tag: tag_class.clone(),
                        arg: label.clone(),
                    },
                ));
                has_arg_error = true;
                continue;
            }
            bound_exprs[param_idx] = Some((arg.expr, arg_span));
        } else {
            if seen_named {
                diagnostics.push((
                    arg_span,
                    TirTypeError::TagPositionalAfterNamed {
                        tag: tag_class.clone(),
                    },
                ));
                has_arg_error = true;
                continue;
            }
            if next_positional >= params.len() {
                diagnostics.push((
                    arg_span,
                    TirTypeError::TagTooManyArgs {
                        tag: tag_class.clone(),
                        expected: params.len(),
                        got: next_positional + 1,
                    },
                ));
                has_arg_error = true;
                next_positional += 1;
                continue;
            }
            bound_exprs[next_positional] = Some((arg.expr, arg_span));
            next_positional += 1;
        }
    }

    let facts = Facts::judging(db, FxHashMap::default());
    let mut param_args = Vec::with_capacity(params.len());

    for (idx, param) in params.iter().enumerate() {
        let Some((expr_id, arg_span)) = bound_exprs[idx] else {
            if param.mode == FunctionParamMode::Required {
                diagnostics.push((
                    tag.span,
                    TirTypeError::TagMissingRequiredArg {
                        tag: tag_class.clone(),
                        param: param
                            .name
                            .clone()
                            .unwrap_or_else(|| Name::new(format!("arg{idx}"))),
                    },
                ));
                has_arg_error = true;
            }
            param_args.push(None);
            continue;
        };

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
                        TirTypeError::TagArgTypeMismatch {
                            tag: tag_class.clone(),
                            param: param
                                .name
                                .clone()
                                .unwrap_or_else(|| Name::new(format!("arg{idx}"))),
                            expected: param.ty.clone(),
                            found: val_ty,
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

#[derive(Default)]
struct TagPurityCtx<'db> {
    funcs: HashSet<baml_compiler2_hir::loc::FunctionLoc<'db>>,
    ifaces: HashSet<(crate::extern_loc::InterfaceRef<'db>, Name)>,
    dispatches: HashSet<(Name, Option<Ty>, Option<Ty>)>,
}

/// Returns `true` iff `func` is proven free of IO/Suspend effects, opaque calls
/// (`Hole::Top`), and unresolved indirect calls (`Hole::Indirect`). Virtual
/// interface calls (`Hole::InterfaceMethod`) and implicit construct dispatches
/// (`Hole::Dispatch`) are resolved against matching visible implementations.
fn tag_callable_is_pure<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    root: baml_base::SourceRoot,
    func: FunctionRef<'db>,
    ctx: &mut TagPurityCtx<'db>,
) -> bool {
    match func {
        DeclRef::Source(func_loc) => {
            if !ctx.funcs.insert(func_loc) {
                return true;
            }
            let analysis = crate::effects::function_analysis(db, func_loc);
            // Check non-dispatch effects on the body summary first (which
            // already includes `defaults.all_code` from `effects.rs`).
            if !tag_non_dispatch_effects_are_pure(db, root, &analysis.effects, ctx) {
                return false;
            }
            if analysis
                .effects
                .holes
                .iter()
                .any(|h| matches!(h, crate::effects::Hole::Dispatch(_)))
                && !source_body_dispatches_are_pure(
                    db,
                    root,
                    baml_compiler2_hir::body::BodyOwnerId::Function(func_loc),
                    &analysis.call_effects,
                    &analysis.effects,
                    ctx,
                )
            {
                return false;
            }
            // Parameter defaults execute whenever a caller omits the argument
            // (and `effects.rs` joins `defaults.all_code` into `analysis.effects`
            // for every call), so always validate parameter-default dispatches
            // for both `build_tag` itself and any recursive helper it calls.
            for eff in analysis.defaults.values() {
                if !tag_non_dispatch_effects_are_pure(db, root, eff, ctx) {
                    return false;
                }
            }
            for eff in analysis.default_call_effects.values() {
                if !tag_non_dispatch_effects_are_pure(db, root, eff, ctx) {
                    return false;
                }
            }
            let defaults_have_dispatch = analysis.defaults.values().any(|eff| {
                eff.holes
                    .iter()
                    .any(|h| matches!(h, crate::effects::Hole::Dispatch(_)))
            }) || analysis.default_call_effects.values().any(|eff| {
                eff.holes
                    .iter()
                    .any(|h| matches!(h, crate::effects::Hole::Dispatch(_)))
            });
            !defaults_have_dispatch
                || source_body_dispatches_are_pure(
                    db,
                    root,
                    baml_compiler2_hir::body::BodyOwnerId::ParameterDefaults(func_loc),
                    &analysis.default_call_effects,
                    &analysis.effects,
                    ctx,
                )
        }
        DeclRef::External(ext_loc) => {
            let effs = &extern_function_row(db, ext_loc).effects;
            let exported_is_pure = |s: &crate::package_interface::ExportedEffectSet| {
                // Exported effects merge `Hole::InterfaceMethod` (custom
                // interfaces without interface identity) and `Hole::Dispatch`
                // into `dispatched_methods`, so reject any non-empty
                // `dispatched_methods` conservatively rather than misclassifying
                // a custom interface call as builtin dispatch.
                s.tags_bits == 0 && !s.opaque && !s.indirect && s.dispatched_methods.is_empty()
            };
            exported_is_pure(&effs.call) && effs.defaults.iter().all(|(_, s)| exported_is_pure(s))
        }
    }
}

fn tag_non_dispatch_effects_are_pure<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    root: baml_base::SourceRoot,
    eff: &crate::effects::Effects<'db>,
    ctx: &mut TagPurityCtx<'db>,
) -> bool {
    if !eff.tags.is_empty() {
        return false;
    }
    for hole in &eff.holes {
        match hole {
            crate::effects::Hole::Top | crate::effects::Hole::Indirect => return false,
            crate::effects::Hole::Param(_) | crate::effects::Hole::Dispatch(_) => {}
            crate::effects::Hole::InterfaceMethod { interface, method } => {
                if !resolve_interface_method_is_pure(db, root, *interface, method, ctx) {
                    return false;
                }
            }
        }
    }
    true
}

fn tag_effects_are_pure<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    root: baml_base::SourceRoot,
    eff: &crate::effects::Effects<'db>,
    ctx: &mut TagPurityCtx<'db>,
) -> bool {
    if !tag_non_dispatch_effects_are_pure(db, root, eff, ctx) {
        return false;
    }
    for hole in &eff.holes {
        if let crate::effects::Hole::Dispatch(method) = hole
            && !resolve_dispatch_method_is_pure(db, root, method, None, None, ctx)
        {
            return false;
        }
    }
    true
}

/// Resolve `Hole::Dispatch` sites in a source body with the exact expression
/// and receiver types at each call or construct site (avoiding false positives
/// from unrelated types or unrelated interfaces that happen to share a method
/// name like `add`).
fn source_body_dispatches_are_pure<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    root: baml_base::SourceRoot,
    owner: baml_compiler2_hir::body::BodyOwnerId<'db>,
    call_effects: &std::collections::HashMap<
        baml_compiler2_ast::ExprId,
        crate::effects::Effects<'db>,
    >,
    fallback_effects: &crate::effects::Effects<'db>,
    ctx: &mut TagPurityCtx<'db>,
) -> bool {
    let body = baml_compiler2_hir::body::body(db, owner);
    let Some(expr_body) = body.expr_body() else {
        // Builtin/native leaf with `//baml:dispatches`: no local expression body.
        return tag_effects_are_pure(db, root, fallback_effects, ctx);
    };
    let inference = crate::infer::infer_body(db, owner);
    let facts = Facts::judging(db, FxHashMap::default());
    let for_collections: HashSet<baml_compiler2_ast::ExprId> = expr_body
        .stmts
        .values()
        .filter_map(|stmt| match stmt {
            baml_compiler2_ast::Stmt::For { collection, .. } => Some(*collection),
            _ => None,
        })
        .collect();
    for (&expr_id, eff) in call_effects {
        let dispatched: Vec<&Name> = eff
            .holes
            .iter()
            .filter_map(|h| match h {
                crate::effects::Hole::Dispatch(m) => Some(m),
                _ => None,
            })
            .collect();
        if dispatched.is_empty() {
            continue;
        }
        let is_for_coll = for_collections.contains(&expr_id);
        let non_for_dispatch =
            |method: &Name| -> bool { !is_for_coll || !matches!(method.as_str(), "iter" | "next") };

        // 1. Check the expression's own operator / index / map / call dispatch.
        match &expr_body.exprs[expr_id] {
            Expr::Call { callee, .. } | Expr::OptionalCall { callee, .. } => {
                match inference.callee_resolution(*callee) {
                    Some(
                        crate::infer::MemberResolution::Free { func }
                        | crate::infer::MemberResolution::Method {
                            callee:
                                crate::infer::MethodCallee::Inherent(func)
                                | crate::infer::MethodCallee::Concrete { func, .. },
                            ..
                        },
                    ) => {
                        if !tag_callable_is_pure(db, root, *func, ctx) {
                            return false;
                        }
                    }
                    _ => {
                        for &method in &dispatched {
                            if !resolve_dispatch_method_is_pure(db, root, method, None, None, ctx) {
                                return false;
                            }
                        }
                    }
                }
            }
            Expr::Binary { lhs, rhs, .. } => {
                let lhs_ty = inference.type_of_expr.get(lhs);
                let rhs_ty = inference.type_of_expr.get(rhs);
                let lhs_recv = lhs_ty.and_then(|ty| concrete_receiver_ty(&facts, ty));
                for &method in &dispatched {
                    if !non_for_dispatch(method) {
                        continue;
                    }
                    if matches!(method.as_str(), "eq" | "neq" | "hash") {
                        // Structural equality/hashing walks nested fields and
                        // container elements at runtime, invoking each nested
                        // type's `Equals` hook.
                        for operand_ty in [lhs_ty, rhs_ty] {
                            if !check_structural_dispatch_is_pure(
                                db, root, &facts, method, operand_ty, ctx,
                            ) {
                                return false;
                            }
                        }
                    } else if !resolve_dispatch_method_is_pure(
                        db,
                        root,
                        method,
                        lhs_recv.as_ref(),
                        rhs_ty,
                        ctx,
                    ) {
                        return false;
                    }
                }
            }
            Expr::Unary { expr, .. } => {
                let recv = inference
                    .type_of_expr
                    .get(expr)
                    .and_then(|ty| concrete_receiver_ty(&facts, ty));
                for &method in &dispatched {
                    if !non_for_dispatch(method) {
                        continue;
                    }
                    if !resolve_dispatch_method_is_pure(db, root, method, recv.as_ref(), None, ctx)
                    {
                        return false;
                    }
                }
            }
            Expr::Index { base, index, .. } | Expr::OptionalIndex { base, index, .. } => {
                let index_ty = inference.type_of_expr.get(index);
                let key_ty = inference.type_of_expr.get(base).map(|ty| {
                    match facts.unfold_alias(ty.clone(), 64) {
                        Ty::Map { key, .. } => (*key).clone(),
                        other => other,
                    }
                });
                let key_recv = key_ty
                    .as_ref()
                    .and_then(|ty| concrete_receiver_ty(&facts, ty));
                for &method in &dispatched {
                    if !non_for_dispatch(method) {
                        continue;
                    }
                    if matches!(method.as_str(), "eq" | "neq" | "hash") {
                        if !check_structural_dispatch_is_pure(
                            db,
                            root,
                            &facts,
                            method,
                            key_ty.as_ref(),
                            ctx,
                        ) {
                            return false;
                        }
                    } else if !resolve_dispatch_method_is_pure(
                        db,
                        root,
                        method,
                        key_recv.as_ref(),
                        index_ty,
                        ctx,
                    ) {
                        return false;
                    }
                }
            }
            Expr::Map { .. } => {
                let key_ty = inference.type_of_expr.get(&expr_id).and_then(|ty| {
                    match facts.unfold_alias(ty.clone(), 64) {
                        Ty::Map { key, .. } => Some((*key).clone()),
                        _ => None,
                    }
                });
                let key_recv = key_ty
                    .as_ref()
                    .and_then(|ty| concrete_receiver_ty(&facts, ty));
                for &method in &dispatched {
                    if !non_for_dispatch(method) {
                        continue;
                    }
                    if matches!(method.as_str(), "eq" | "neq" | "hash") {
                        if !check_structural_dispatch_is_pure(
                            db,
                            root,
                            &facts,
                            method,
                            key_ty.as_ref(),
                            ctx,
                        ) {
                            return false;
                        }
                    } else if !resolve_dispatch_method_is_pure(
                        db,
                        root,
                        method,
                        key_recv.as_ref(),
                        None,
                        ctx,
                    ) {
                        return false;
                    }
                }
            }
            _ => {
                for &method in &dispatched {
                    if !non_for_dispatch(method) {
                        continue;
                    }
                    if !resolve_dispatch_method_is_pure(db, root, method, None, None, ctx) {
                        return false;
                    }
                }
            }
        }

        // 2. Orthogonally validate `for (let x in expr)` iteration dispatches
        // (`iter` and `next`), which `effects.rs` attributes to `expr_id`
        // regardless of whether `expr` is a path, call, binary operator, etc.
        if is_for_coll {
            let coll_ty = inference
                .type_of_expr
                .get(&expr_id)
                .map(|ty| facts.unfold_alias(ty.clone(), 64));
            // Built-in list, map, and string iterators live in stdlib and are pure.
            if matches!(coll_ty, Some(Ty::List(_) | Ty::Map { .. } | Ty::String)) {
                continue;
            }
            let coll_recv = coll_ty
                .as_ref()
                .and_then(|ty| concrete_receiver_ty(&facts, ty));
            for &method in &dispatched {
                match method.as_str() {
                    "iter" => {
                        if !resolve_dispatch_method_is_pure(
                            db,
                            root,
                            method,
                            coll_recv.as_ref(),
                            None,
                            ctx,
                        ) {
                            return false;
                        }
                    }
                    "next" => {
                        if let Some(ref coll_recv_ty) = coll_recv
                            && let Some(iter_tys) =
                                resolve_for_iterator_tys(db, root, &facts, coll_recv_ty)
                        {
                            for iter_ty in &iter_tys {
                                if !resolve_dispatch_method_is_pure(
                                    db,
                                    root,
                                    method,
                                    Some(iter_ty),
                                    None,
                                    ctx,
                                ) {
                                    return false;
                                }
                            }
                        } else if !resolve_dispatch_method_is_pure(
                            db, root, method, None, None, ctx,
                        ) {
                            return false;
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    true
}

/// Check a structural-walk dispatch (`eq`, `neq`, `hash`) against every nominal
/// class/enum type reachable through `operand_ty` (including nested class fields
/// and container elements). Falls back to an unnarrowed check (`None`) when any
/// reachable position is dynamic/opaque (e.g. an interface, type variable, or
/// unknown type).
fn check_structural_dispatch_is_pure<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    root: baml_base::SourceRoot,
    facts: &Facts<'_>,
    method: &Name,
    operand_ty: Option<&Ty>,
    ctx: &mut TagPurityCtx<'db>,
) -> bool {
    let Some(ty) = operand_ty else {
        return resolve_dispatch_method_is_pure(db, root, method, None, None, ctx);
    };
    let Some(reachable) = collect_structural_receiver_tys(db, facts, ty) else {
        return resolve_dispatch_method_is_pure(db, root, method, None, None, ctx);
    };
    reachable
        .iter()
        .all(|recv_ty| resolve_dispatch_method_is_pure(db, root, method, Some(recv_ty), None, ctx))
}

/// Returns `true` iff normal implementation resolution (including generic
/// bindings and trait bounds) proves that `cls_ty` has an explicit
/// `baml.ops.Equals` implementation replacing structural field traversal.
fn has_custom_equals_impl(db: &dyn baml_compiler2_hir::Db, cls_ty: &Ty) -> bool {
    let Some(equals_iface) = dispatch_lang_interface(db, "eq") else {
        return false;
    };
    let target = baml_type::InferInterface::new(equals_iface, Box::default(), Box::default());
    let interned = baml_type::interned::Ty::from_plain(cls_ty);
    crate::impls::resolve_impl(db, &interned, &target).is_some()
}

fn collect_structural_receiver_tys(
    db: &dyn baml_compiler2_hir::Db,
    facts: &Facts<'_>,
    ty: &Ty,
) -> Option<Vec<Ty>> {
    fn walk(
        db: &dyn baml_compiler2_hir::Db,
        facts: &Facts<'_>,
        ty: &Ty,
        visited: &mut HashSet<Ty>,
        out: &mut Vec<Ty>,
        depth: usize,
    ) -> bool {
        if depth == 0 {
            return false;
        }
        match facts.unfold_alias(ty.clone(), 64) {
            Ty::Int
            | Ty::Float
            | Ty::String
            | Ty::Bool
            | Ty::Null
            | Ty::Never
            | Ty::Literal(_, _) => true,
            Ty::List(elem) => walk(db, facts, &elem, visited, out, depth - 1),
            Ty::Map { key, value } => {
                walk(db, facts, &key, visited, out, depth - 1)
                    && walk(db, facts, &value, visited, out, depth - 1)
            }
            Ty::Tuple(elems) | Ty::Union(elems) => elems
                .iter()
                .all(|e| walk(db, facts, e, visited, out, depth - 1)),
            Ty::Enum(qtn) | Ty::EnumVariant(qtn, _) => {
                let enum_ty = Ty::Enum(qtn);
                if visited.insert(enum_ty.clone()) {
                    out.push(enum_ty);
                }
                true
            }
            Ty::Class(qtn, args) => {
                let cls_ty = Ty::Class(qtn.clone(), args.clone());
                if !visited.insert(cls_ty.clone()) {
                    return true;
                }
                out.push(cls_ty.clone());
                // Stop structural field traversal only when normal impl
                // resolution proves an explicit `baml.ops.Equals` hook applies
                // to `cls_ty` (its own body is still validated via `out`).
                if has_custom_equals_impl(db, &cls_ty) {
                    return true;
                }
                let Some(class_ref) = crate::layout::class_ref_of(db, &qtn) else {
                    return false;
                };
                let params = crate::layout::class_generic_params(db, class_ref);
                let bindings: baml_type::unify::TypeBindings =
                    params.into_iter().zip(args.iter().cloned()).collect();
                for (_, field_ty) in crate::layout::class_fields(db, class_ref) {
                    let concrete_field_ty = if bindings.is_empty() {
                        field_ty
                    } else {
                        baml_type::unify::substitute_ty(&field_ty, &bindings)
                    };
                    if !walk(db, facts, &concrete_field_ty, visited, out, depth - 1) {
                        return false;
                    }
                }
                true
            }
            _ => false,
        }
    }

    let mut visited = HashSet::new();
    let mut out = Vec::new();
    walk(db, facts, ty, &mut visited, &mut out, 32).then_some(out)
}

/// Resolve the concrete nominal iterator type(s) returned by `coll_ty`'s
/// `baml.iter.Iterable.iter` implementation(s), substituting concrete
/// collection type arguments into generic iterator return types when normal
/// implementation resolution succeeds. Returns `None` if the iterator type
/// cannot be narrowed statically, in which case the caller falls back to
/// checking all visible `Iterator.next` impls.
fn resolve_for_iterator_tys(
    db: &dyn baml_compiler2_hir::Db,
    root: baml_base::SourceRoot,
    type_facts: &Facts<'_>,
    coll_ty: &Ty,
) -> Option<Vec<Ty>> {
    let iterable_iface = dispatch_lang_interface(db, "iter")?;
    let iter_name = Name::new("iter");

    // Fast & exact path: use normal impl resolution so generic bindings
    // (e.g. `T = int` for `Box<int>`) are substituted into `BoxIter<T>`.
    let target =
        baml_type::InferInterface::new(iterable_iface.clone(), Box::default(), Box::default());
    let interned_coll = baml_type::interned::Ty::from_plain(coll_ty);
    if let Some(resolved) = crate::impls::resolve_impl(db, &interned_coll, &target) {
        let plain_bindings: baml_type::unify::TypeBindings = resolved
            .bindings
            .iter()
            .filter_map(|(k, v)| {
                baml_type::interned::ClosedTy::try_from(v.clone())
                    .ok()
                    .map(|closed| (k.clone(), closed.to_plain()))
            })
            .collect();
        let provided = resolved.provided_method(db, &iter_name)?;
        return match provided {
            DeclRef::Source(func_loc) => {
                extract_source_iter_tys(db, type_facts, func_loc, &plain_bindings)
            }
            DeclRef::External(ext_loc) => {
                let raw_ret = &extern_function_row(db, ext_loc).return_type;
                let substituted = if plain_bindings.is_empty() {
                    raw_ret.clone()
                } else {
                    baml_type::unify::substitute_ty(raw_ret, &plain_bindings)
                };
                concrete_receiver_ty(type_facts, &substituted).map(|ty| vec![ty])
            }
        };
    }

    // Fallback scan when `resolve_impl` could not narrow (e.g. recursive alias
    // exhaustion): match conservatively against visible impls.
    let empty_bindings = baml_type::unify::TypeBindings::default();
    let mut iter_tys = Vec::new();
    for &package in baml_compiler2_hir::package::visible_packages(db, root) {
        for impl_facts in crate::impls::package_resolved_impls(db, package) {
            if impl_facts.interface.name != iterable_iface {
                continue;
            }
            let for_plain = impl_facts.for_ty_pattern.to_plain();
            if matches!(
                type_facts.unfold_alias(for_plain.clone(), 64),
                Ty::TypeVar(_) | Ty::Unknown | Ty::Error
            ) {
                // Blanket impl could match `coll_ty`; fall back conservatively.
                return None;
            }
            if !impl_pattern_may_match(type_facts, &for_plain, coll_ty) {
                continue;
            }
            let provided = impl_facts.provided_method(db, &iter_name)?;
            let matched = match provided {
                DeclRef::Source(func_loc) => {
                    extract_source_iter_tys(db, type_facts, func_loc, &empty_bindings)?
                }
                DeclRef::External(ext_loc) => {
                    let raw_ret = &extern_function_row(db, ext_loc).return_type;
                    vec![concrete_receiver_ty(type_facts, raw_ret)?]
                }
            };
            for ty in matched {
                if !iter_tys.contains(&ty) {
                    iter_tys.push(ty);
                }
            }
        }
    }
    (!iter_tys.is_empty()).then_some(iter_tys)
}

fn extract_source_iter_tys(
    db: &dyn baml_compiler2_hir::Db,
    type_facts: &Facts<'_>,
    provided: baml_compiler2_hir::loc::FunctionLoc<'_>,
    bindings: &baml_type::unify::TypeBindings,
) -> Option<Vec<Ty>> {
    let apply_bindings = |ty: &Ty| -> Ty {
        if bindings.is_empty() {
            ty.clone()
        } else {
            baml_type::unify::substitute_ty(ty, bindings)
        }
    };
    let sig = crate::lower::function_signature(db, provided);
    let ret = apply_bindings(&sig.ret);
    if let Some(ty) = concrete_receiver_ty(type_facts, &ret) {
        return Some(vec![ty]);
    }
    // `baml.iter.Iterable.iter` often declares the interface return type
    // `Iterator<Item = ..., Error = ...>` while returning `self` or a concrete
    // iterator struct; inspect the body's returned expressions when unambiguous.
    let body = baml_compiler2_hir::body::body(
        db,
        baml_compiler2_hir::body::BodyOwnerId::Function(provided),
    );
    let expr_body = body.expr_body()?;
    if expr_body
        .exprs
        .values()
        .any(|e| matches!(e, Expr::Lambda(_)))
    {
        return None;
    }
    let inf = crate::infer::infer_body(
        db,
        baml_compiler2_hir::body::BodyOwnerId::Function(provided),
    );
    let mut iter_tys = Vec::new();
    let mut found_ret = false;
    for stmt in expr_body.stmts.values() {
        match stmt {
            baml_compiler2_ast::Stmt::Return(Some(ret_expr)) => {
                let ret_ty = apply_bindings(inf.type_of_expr.get(ret_expr)?);
                let ty = concrete_receiver_ty(type_facts, &ret_ty)?;
                if !iter_tys.contains(&ty) {
                    iter_tys.push(ty);
                }
                found_ret = true;
            }
            baml_compiler2_ast::Stmt::Return(None) => return None,
            _ => {}
        }
    }
    let tail_expr = expr_body
        .root_expr
        .and_then(|root_expr| match &expr_body.exprs[root_expr] {
            Expr::Block { tail_expr, .. } => *tail_expr,
            _ => Some(root_expr),
        });
    if let Some(tail) = tail_expr {
        let tail_ty = apply_bindings(inf.type_of_expr.get(&tail)?);
        if !matches!(type_facts.unfold_alias(tail_ty.clone(), 64), Ty::Never) {
            let ty = concrete_receiver_ty(type_facts, &tail_ty)?;
            if !iter_tys.contains(&ty) {
                iter_tys.push(ty);
            }
            found_ret = true;
        }
    }
    (found_ret && !iter_tys.is_empty()).then_some(iter_tys)
}

fn concrete_receiver_ty(facts: &Facts<'_>, ty: &Ty) -> Option<Ty> {
    match facts.unfold_alias(ty.clone(), 64) {
        Ty::Class(qtn, args) => Some(Ty::Class(qtn, args)),
        Ty::Enum(qtn) | Ty::EnumVariant(qtn, _) => Some(Ty::Enum(qtn)),
        _ => None,
    }
}

/// Conservative type-level match between an impl's `for_ty_pattern` (which may
/// contain `Ty::TypeVar` for the impl's generic params) and a concrete receiver
/// `Ty`. Returns `true` if `concrete` could possibly match `pattern`, bounding
/// recursive alias expansion with both a shared depth budget and a visited-pair
/// set (conservatively returning `true` on cycle/exhaustion).
fn impl_pattern_may_match(facts: &Facts<'_>, pattern: &Ty, concrete: &Ty) -> bool {
    fn go(
        facts: &Facts<'_>,
        pattern: &Ty,
        concrete: &Ty,
        visited: &mut HashSet<(Ty, Ty)>,
        depth: usize,
    ) -> bool {
        if depth == 0 {
            return true;
        }
        if !visited.insert((pattern.clone(), concrete.clone())) {
            return true;
        }
        let p = facts.unfold_alias(pattern.clone(), 64);
        let c = facts.unfold_alias(concrete.clone(), 64);
        match (&p, &c) {
            (Ty::TypeVar(_) | Ty::Unknown | Ty::Error, _)
            | (_, Ty::TypeVar(_) | Ty::Unknown | Ty::Error) => true,
            (Ty::Class(pn, pargs), Ty::Class(cn, cargs)) => {
                pn == cn
                    && pargs.len() == cargs.len()
                    && pargs
                        .iter()
                        .zip(cargs)
                        .all(|(pa, ca)| go(facts, pa, ca, visited, depth - 1))
            }
            (Ty::Enum(pn), Ty::Enum(cn) | Ty::EnumVariant(cn, _)) => pn == cn,
            (Ty::List(pe), Ty::List(ce)) => go(facts, pe, ce, visited, depth - 1),
            (Ty::Map { key: pk, value: pv }, Ty::Map { key: ck, value: cv }) => {
                go(facts, pk, ck, visited, depth - 1) && go(facts, pv, cv, visited, depth - 1)
            }
            (Ty::Tuple(ps), Ty::Tuple(cs)) => {
                ps.len() == cs.len()
                    && ps
                        .iter()
                        .zip(cs)
                        .all(|(pa, ca)| go(facts, pa, ca, visited, depth - 1))
            }
            (Ty::Int, Ty::Int | Ty::Literal(baml_type::Literal::Int(_), _))
            | (Ty::Float, Ty::Float | Ty::Literal(baml_type::Literal::Float(_), _))
            | (Ty::String, Ty::String | Ty::Literal(baml_type::Literal::String(_), _))
            | (Ty::Bool, Ty::Bool | Ty::Literal(baml_type::Literal::Bool(_), _))
            | (Ty::Null, Ty::Null) => true,
            (Ty::Union(_), _) | (_, Ty::Union(_)) => true,
            _ => p == c,
        }
    }

    let mut visited = HashSet::new();
    go(facts, pattern, concrete, &mut visited, 32)
}

/// The `baml` stdlib interface that owns an implicit `Hole::Dispatch` method.
fn dispatch_lang_interface(db: &dyn baml_compiler2_hir::Db, method: &str) -> Option<DeclName> {
    let lang = baml_compiler2_hir::package::lang_roots(db);
    let baml = lang.get(baml_base::LangPackage::Baml)?;
    let (ns, iface): (&[&str], &str) = match method {
        "add" => (&["ops"], "Add"),
        "sub" => (&["ops"], "Subtract"),
        "mul" => (&["ops"], "Multiply"),
        "div" => (&["ops"], "Divide"),
        "rem" => (&["ops"], "Remainder"),
        "bit_and" => (&["ops"], "BitAnd"),
        "bit_or" => (&["ops"], "BitOr"),
        "bit_xor" => (&["ops"], "BitXor"),
        "shl" => (&["ops"], "ShiftLeft"),
        "shr" => (&["ops"], "ShiftRight"),
        "lt" | "le" | "gt" | "ge" | "cmp" => (&["ops"], "Compare"),
        "eq" | "neq" | "hash" => (&["ops"], "Equals"),
        "neg" => (&["ops"], "Negate"),
        "index" => (&["ops"], "Index"),
        "iter" => (&["iter"], "Iterable"),
        "next" => (&["iter"], "Iterator"),
        "to_string" => (&[], "ToString"),
        _ => return None,
    };
    Some(DeclName::in_root(
        baml,
        ns.iter().map(|s| Name::new(*s)).collect(),
        Name::new(iface),
    ))
}

fn dispatch_iface_takes_arg(method: &str) -> bool {
    matches!(
        method,
        "add"
            | "sub"
            | "mul"
            | "div"
            | "rem"
            | "bit_and"
            | "bit_or"
            | "bit_xor"
            | "shl"
            | "shr"
            | "index"
    )
}

fn dispatch_default_delegate_method(method: &str) -> Option<&'static str> {
    match method {
        "neq" => Some("eq"),
        "lt" | "le" | "gt" | "ge" => Some("cmp"),
        _ => None,
    }
}

/// Check visible `implements` blocks matching the `baml` dispatch interface for
/// `method` (narrowed via normal bound-aware `resolve_impl_checked` when
/// `receiver_ty` is known).
///
/// When `receiver_ty` is `None` (unnarrowed wildcard), `SourceRootKind::Stdlib`
/// is skipped because stdlib resource types (e.g. `baml.http.SseStream`) cannot
/// be constructed inside a pure `build_tag`. When `receiver_ty` is `Some(_)`,
/// stdlib impls ARE checked so delegating stdlib adapters like
/// `baml.iter.Enumerate` propagate their delegated `Iterator.next` effects.
fn resolve_dispatch_method_is_pure<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    root: baml_base::SourceRoot,
    method: &Name,
    receiver_ty: Option<&Ty>,
    iface_arg_ty: Option<&Ty>,
    ctx: &mut TagPurityCtx<'db>,
) -> bool {
    if !ctx
        .dispatches
        .insert((method.clone(), receiver_ty.cloned(), iface_arg_ty.cloned()))
    {
        return true;
    }
    let target_iface = dispatch_lang_interface(db, method.as_str());
    let type_facts = Facts::judging(db, FxHashMap::default());

    // Exact bound-aware resolution when we know the receiver and concrete interface args.
    if let (Some(recv), Some(expected_iface)) = (receiver_ty, target_iface.as_ref()) {
        let unfolded_arg = iface_arg_ty.map(|arg| type_facts.unfold_alias(arg.clone(), 64));
        let iface_generics: Option<Box<[baml_type::interned::Ty]>> =
            if !dispatch_iface_takes_arg(method.as_str()) {
                Some(Box::default())
            } else {
                match unfolded_arg.as_ref() {
                    Some(arg) if !matches!(arg, Ty::TypeVar(_) | Ty::Unknown | Ty::Error) => {
                        Some(Box::new([baml_type::interned::Ty::from_plain(arg)]) as Box<[_]>)
                    }
                    _ => None,
                }
            };
        if let Some(generics) = iface_generics {
            let target =
                baml_type::InferInterface::new(expected_iface.clone(), generics, Box::default());
            let interned_recv = baml_type::interned::Ty::from_plain(recv);
            match crate::impls::resolve_impl_checked(db, &interned_recv, &target) {
                crate::impls::ImplResolution::Resolved(resolved) => {
                    let provided = resolved.provided_method(db, method).or_else(|| {
                        dispatch_default_delegate_method(method.as_str())
                            .and_then(|fb| resolved.provided_method(db, &Name::new(fb)))
                    });
                    return provided
                        .is_none_or(|fn_ref| tag_callable_is_pure(db, root, fn_ref, ctx));
                }
                crate::impls::ImplResolution::NotFound => {
                    // When the RHS/index operand is a union (e.g. `int | string`)
                    // and no impl matches the union directly, ordinary operator
                    // dispatch checks each member individually — validate every
                    // member's impl before concluding none apply.
                    if dispatch_iface_takes_arg(method.as_str())
                        && let Some(Ty::Union(members)) = unfolded_arg.as_ref()
                    {
                        return members.iter().all(|member| {
                            resolve_dispatch_method_is_pure(
                                db,
                                root,
                                method,
                                receiver_ty,
                                Some(member),
                                ctx,
                            )
                        });
                    }
                    // No explicit impl applies to `(recv, target)` after
                    // checking generic bindings and bounds.
                    return true;
                }
                crate::impls::ImplResolution::Exhausted => {
                    // Fall through to bounded pattern-based scan conservatively.
                }
            }
        }
    }

    for &package in baml_compiler2_hir::package::visible_packages(db, root) {
        if receiver_ty.is_none() && package.kind(db) == baml_base::SourceRootKind::Stdlib {
            continue;
        }
        for impl_facts in crate::impls::package_resolved_impls(db, package) {
            if let Some(ref expected_iface) = target_iface
                && impl_facts.interface.name != *expected_iface
            {
                continue;
            }
            if let Some(recv) = receiver_ty {
                let for_plain = impl_facts.for_ty_pattern.to_plain();
                if !impl_pattern_may_match(&type_facts, &for_plain, recv) {
                    continue;
                }
            }
            let provided = impl_facts.provided_method(db, method).or_else(|| {
                dispatch_default_delegate_method(method.as_str())
                    .and_then(|fb| impl_facts.provided_method(db, &Name::new(fb)))
            });
            if let Some(provided) = provided
                && !tag_callable_is_pure(db, root, provided, ctx)
            {
                return false;
            }
        }
    }
    true
}

fn resolve_interface_method_is_pure<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    root: baml_base::SourceRoot,
    interface: crate::extern_loc::InterfaceRef<'db>,
    method: &Name,
    ctx: &mut TagPurityCtx<'db>,
) -> bool {
    if !ctx.ifaces.insert((interface, method.clone())) {
        return true;
    }
    match interface {
        DeclRef::Source(iface_loc) => {
            // Check the interface's default method body, if any.
            let iface_data = baml_compiler2_hir::item_data::interface_data(db, iface_loc);
            if let Some(&default_fn) = iface_data.methods.iter().find(|&&m| {
                baml_compiler2_hir::item_data::function_data(db, m).name == *method
                    && !matches!(
                        baml_compiler2_hir::body::function_body(db, m).as_ref(),
                        baml_compiler2_hir::body::FunctionBody::Missing
                    )
            }) && !tag_callable_is_pure(db, root, DeclRef::Source(default_fn), ctx)
            {
                return false;
            }
            // Check every visible source implementation of this interface.
            // For `baml.ToString` (string interpolation) and `baml.iter.Iterable` /
            // `baml.iter.Iterator` (delegated from stdlib iterator adapters), skip
            // stdlib resource types (whose constructors already carry IO effects
            // and cannot be created inside a pure `build_tag`) while checking
            // every visible user/dependency implementation. (For stdlib adapters
            // like `baml.iter.Enumerate` holding a dynamic `Iterator` interface
            // field, this intentionally stays conservative across visible user
            // `Iterator.next` impls rather than doing interprocedural field-source
            // dataflow.)
            let is_baml_pkg = baml_compiler2_hir::package::lang_roots(db).is(
                baml_base::LangPackage::Baml,
                file_package(db, iface_loc.file(db)).root,
            );
            let skip_stdlib_impls = is_baml_pkg
                && matches!(
                    (iface_data.name.as_str(), method.as_str()),
                    ("ToString", "to_string") | ("Iterator", "next") | ("Iterable", "iter")
                );
            for &impl_loc in crate::impls::impls_naming_interface(db, root, iface_loc) {
                if skip_stdlib_impls
                    && file_package(db, impl_loc.file(db)).root.kind(db)
                        == baml_base::SourceRootKind::Stdlib
                {
                    continue;
                }
                let Some(facts) = crate::impls::impl_facts(db, impl_loc).resolved() else {
                    continue;
                };
                if let Some(&provided) = facts
                    .methods
                    .iter()
                    .find(|&&m| baml_compiler2_hir::item_data::function_data(db, m).name == *method)
                    && !tag_callable_is_pure(db, root, DeclRef::Source(provided), ctx)
                {
                    return false;
                }
            }
            true
        }
        DeclRef::External(_) => {
            // Mounted/precompiled interface implementations cannot be inspected
            // exhaustively here; reject conservatively unless proven pure.
            false
        }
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
