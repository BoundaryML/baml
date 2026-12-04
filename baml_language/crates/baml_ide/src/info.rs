//! Structured symbol information: `type_at` (hover) and
//! `type_info_for_definition`, the extraction core shared with `describe`.
//!
//! Regular functions (not Salsa queries) over Salsa-cached compiler data. A
//! cursor position or a resolved definition becomes a serializable
//! [`TypeInfo`]; presentation stays with the consumers (markdown in the LSP
//! protocol layer, ANSI/plain text in the CLI, `--json` via serde).
//!
//! ## Resolution cases
//!
//! - `ResolvedName::Item(Definition::Function(_))` — builds `TypeInfo::Function`
//!   with params and return type from `function_signature`.
//!
//! - `ResolvedName::Item(Definition::Class(_))` — builds `TypeInfo::Class`
//!   with field names and types from `resolve_class_fields`.
//!
//! - `ResolvedName::Item(Definition::Enum(_))` — builds `TypeInfo::Enum`
//!   with variant names from `enum_data`.
//!
//! - `ResolvedName::Item(Definition::TypeAlias(_))` — builds `TypeInfo::TypeAlias`
//!   with the expansion type from `resolve_type_alias`.
//!
//! - `ResolvedName::Item(Definition::Let(_))` — builds `TypeInfo::OtherItem`
//!   with the kind label the binding was written as (`client` or `let`).
//!
//! - `ResolvedName::Local { definition_site: Some(Parameter(idx)) }` — builds
//!   `TypeInfo::LocalVar` with the parameter type from `function_signature`.
//!
//! - `ResolvedName::Local { definition_site: Some(Statement(stmt_id)) }` — builds
//!   `TypeInfo::LocalVar` with the binding type from `infer_scope_types`.
//!
//! - `ResolvedName::Builtin(def)` — same as the matching `Item` case above.
//!
//! - `ResolvedName::Unknown` or cursor not on a WORD token — returns `None`.

use baml_base::{Name, SourceFile, SourceRoot};
use baml_compiler2_hir::{
    contributions::Definition,
    item_data,
    loc::{DeclRef, FunctionLoc},
    package::ROOT_SEGMENT,
};
use baml_compiler2_hir_ty::package_interface::ExportedFunction;
use baml_syntax::{
    index::TreeIndex,
    nodes::{Attribute, BlockAttr, DottedName, Name as NameNode, TemplateInterp},
    token::{TokenKind, TokenSet as _, sets::StringToken},
    tree::AnyNodeIdOf,
};
use baml_type::BuiltinTypeName;
use serde::Serialize;
use text_size::{TextRange, TextSize};

use crate::{
    render::{self, FnSigParts, SigSlot, SigStyle, TypeForm},
    syntax::TokenRef,
};

// ── TypeInfo ──────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FunctionParamInfo {
    pub name: String,
    pub ty: String,
    pub optional: bool,
}

impl FunctionParamInfo {
    pub fn render(&self) -> String {
        let optional = if self.optional { "?" } else { "" };
        format!("{}{}: {}", self.name, optional, self.ty)
    }
}

/// A class method, captured for the hover "has methods?" check and the
/// describe/test renderers. The full describe listing (with docstring and line
/// range) is carried separately by `describe::MethodRef`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MethodSig {
    pub name: String,
    /// Canonical one-line signature, e.g. `function Greet(self) -> string`.
    pub signature: String,
    /// `true` when the first parameter is named `self`.
    pub is_instance: bool,
    /// For an implements-block method, the block's interface head with its
    /// instantiation (`Multiply<int>`) — the label that tells two same-named
    /// methods provided by different impls apart. `None` for an inherent
    /// method.
    pub implements: Option<String>,
}

/// Hover cap for an interface's rendered member list — see
/// [`TypeInfo::to_hover_block`].
const HOVER_MEMBER_CAP: usize = 8;

/// Structured type/signature info at a cursor position.
///
/// Returned by `type_at` and `type_info_for_definition`. Plain serializable
/// data: hover *markdown* is the LSP protocol layer's rendering of this
/// struct, never produced here; [`Self::to_describe_block`] is the shared
/// plain-text form. Types are carried as canonical strings, which is also
/// the machine (`--json`) contract.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub enum TypeInfo {
    /// A function definition: name, parameters, return type.
    Function {
        name: String,
        params: Vec<FunctionParamInfo>,
        return_type: Option<String>,
        throws: Option<String>,
        note: Option<String>,
        /// The owning namespace path (`baml.http`, `root.util`, `root`).
        owner: Option<String>,
        /// The function's full `///` docstring, if any.
        docstring: Option<String>,
    },
    /// A class definition: name, fields (name + type string), methods. The
    /// impls that apply to it are describe's `implementations` section, never
    /// part of the body block (an in-body `implements` block is not special).
    Class {
        name: String,
        /// Generic type parameter names (e.g. `["T"]`). Rendered as `<T>` after
        /// the class name in the body block; empty for non-generic classes.
        generic_params: Vec<String>,
        fields: Vec<(String, String)>,
        /// Instance + static methods (signatures only). Drives the hover hint
        /// and feeds the test/describe renderers; not shown inline in hover.
        methods: Vec<MethodSig>,
        /// The class's full `///` docstring (all lines), if any.
        docstring: Option<String>,
        /// The owning container path (`user`, `baml.http`).
        owner: Option<String>,
        /// Canonical FQN for the hover "Run `baml describe …`" hint (`string`,
        /// `Foo`, `root.ns.Foo`, `baml.json.JsonObject`).
        canonical_fqn: String,
    },
    /// An enum definition: name, variants, and the methods its impls provide.
    Enum {
        name: String,
        variants: Vec<String>,
        /// Signatures only — the methods the enum's impls provide (an enum
        /// carries no in-body block, but in-body is not special). Drives the
        /// hover hint like a class's; not shown inline.
        methods: Vec<MethodSig>,
        canonical_fqn: String,
        owner: Option<String>,
    },
    /// An interface definition: header plus its declared member surface.
    /// Members are stored in full; hover caps the rendered set
    /// ([`Self::to_hover_block`]) in declaration-priority order —
    /// associated types, fields, required methods, defaulted methods.
    Interface {
        name: String,
        generic_params: Vec<String>,
        /// Rendered `requires` targets.
        requires: Vec<String>,
        /// Rendered associated-type declarations (`type Item extends Bar`).
        associated_types: Vec<String>,
        fields: Vec<(String, String)>,
        /// Signature-only methods (no body).
        required_methods: Vec<MethodSig>,
        /// Methods with default bodies.
        default_methods: Vec<MethodSig>,
        docstring: Option<String>,
        owner: Option<String>,
        /// Canonical FQN for the hover "Run `baml describe …`" hint.
        canonical_fqn: String,
    },
    /// A type alias: name + the expansion type string.
    TypeAlias {
        name: String,
        expansion: String,
        owner: Option<String>,
    },
    /// A named binding or member slot: a local, a parameter, or a field.
    LocalVar {
        name: String,
        ty: String,
        /// Introduced by `let`/`for`/pattern/catch — rendered with the `let`
        /// keyword, the way rust-analyzer spells binding provenance.
        /// Parameters and fields are spelled bare.
        is_let: bool,
        /// For members: the owning item's path (`baml.errors.Io`); `None`
        /// for locals and parameters.
        owner: Option<String>,
        /// For a local or parameter that can hold a function: what calling
        /// what it holds can do (BEP-91).
        note: Option<String>,
    },
    /// A declaration or resolved expression already rendered as canonical BAML.
    Symbol {
        declaration: String,
        /// The owning container: a method's receiver subject spelled the way
        /// the reader writes the call (`T[]`, `map<K, V>`,
        /// `user.util.Widget<T>`), an interface member's interface path, an
        /// item's namespace path.
        owner: Option<String>,
        /// The declaration's full `///` docstring, if any.
        docstring: Option<String>,
    },
    /// Concise language documentation for a primitive, literal, or keyword.
    Documentation { label: String, detail: String },
    /// A non-structural top-level item (a `client` or `let` binding).
    OtherItem { name: String, kind: &'static str },
}

impl TypeInfo {
    /// The owning path shown above the declaration (rust-analyzer's
    /// provenance header), when one is known.
    pub fn owner_path(&self) -> Option<&str> {
        match self {
            TypeInfo::Function { owner, .. }
            | TypeInfo::LocalVar { owner, .. }
            | TypeInfo::Class { owner, .. }
            | TypeInfo::Enum { owner, .. }
            | TypeInfo::Interface { owner, .. }
            | TypeInfo::TypeAlias { owner, .. }
            | TypeInfo::Symbol { owner, .. } => owner.as_deref(),
            TypeInfo::Documentation { .. } | TypeInfo::OtherItem { .. } => None,
        }
    }

    /// The docstring shown below the declaration, when one is carried.
    pub fn docs(&self) -> Option<&str> {
        match self {
            TypeInfo::Class { docstring, .. }
            | TypeInfo::Function { docstring, .. }
            | TypeInfo::Interface { docstring, .. }
            | TypeInfo::Symbol { docstring, .. } => docstring.as_deref(),
            TypeInfo::Enum { .. }
            | TypeInfo::TypeAlias { .. }
            | TypeInfo::LocalVar { .. }
            | TypeInfo::Documentation { .. }
            | TypeInfo::OtherItem { .. } => None,
        }
    }

    /// The hover form of [`Self::to_describe_block`]: identical except an
    /// interface's member list is capped (rust-analyzer's `display_limited`
    /// discipline) — the fence stays a summary and `baml describe` renders
    /// the full surface.
    pub fn to_hover_block(&self) -> String {
        match self {
            TypeInfo::Interface { .. } => self.render_interface_block(Some(HOVER_MEMBER_CAP)),
            _ => self.to_describe_block(),
        }
    }

    /// The interface body block: header (`interface Foo<T> requires Bar`)
    /// plus member lines in declaration-priority order — associated types,
    /// fields, required methods, defaulted methods. `cap` bounds the member
    /// count, eliding the tail behind a `// … +N more` line.
    fn render_interface_block(&self, cap: Option<usize>) -> String {
        let TypeInfo::Interface {
            name,
            generic_params,
            requires,
            associated_types,
            fields,
            required_methods,
            default_methods,
            ..
        } = self
        else {
            unreachable!("render_interface_block is only called on Interface");
        };

        let generics = if generic_params.is_empty() {
            String::new()
        } else {
            format!("<{}>", generic_params.join(", "))
        };
        let requires = if requires.is_empty() {
            String::new()
        } else {
            format!(" requires {}", requires.join(", "))
        };
        let header = format!("interface {name}{generics}{requires}");

        let mut members: Vec<String> = Vec::new();
        members.extend(associated_types.iter().map(|assoc| format!("    {assoc};")));
        members.extend(fields.iter().map(|(n, t)| format!("    {n}: {t},")));
        members.extend(
            required_methods
                .iter()
                .map(|method| format!("    {}", method.signature)),
        );
        // A defaulted method's body is an implementation detail the block
        // elides; the `{ ... }` marks that a default exists (an implementor
        // may omit it), distinguishing it from a bare required signature.
        members.extend(
            default_methods
                .iter()
                .map(|method| format!("    {} {{ ... }}", method.signature)),
        );
        if members.is_empty() {
            return header;
        }
        if let Some(cap) = cap
            && members.len() > cap
        {
            let elided = members.len() - cap;
            members.truncate(cap);
            members.push(format!("    // … +{elided} more"));
        }
        format!("{header} {{\n{}\n}}", members.join("\n"))
    }

    /// The canonical BAML block for this item, without code fences, docstring,
    /// or any trailing hint/note. For a class this is the **fields-only** body
    /// (`class Foo {\n    bar: int,\n}`): methods are surfaced separately by
    /// `describe`, never inside the body block. Shared by
    /// [`Self::to_hover_block`] (which wraps it) and `describe::build_shape`.
    pub fn to_describe_block(&self) -> String {
        match self {
            TypeInfo::Function {
                name,
                params,
                return_type,
                throws,
                ..
            } => {
                let param_strs: Vec<String> =
                    params.iter().map(FunctionParamInfo::render).collect();
                // Both clauses always render: a declaration missing its
                // mandatory return type is an error state, and an absent
                // throws string means the contract is inferred from a body
                // this data could not see.
                let ret = format!(
                    " -> {}",
                    return_type.as_deref().unwrap_or(render::MISSING_RETURN)
                );
                let throws = format!(
                    " throws {}",
                    throws.as_deref().unwrap_or(render::PENDING_INFERENCE)
                );
                format!(
                    "function {}({}){}{throws}",
                    name,
                    param_strs.join(", "),
                    ret
                )
            }
            TypeInfo::Class {
                name,
                generic_params,
                fields,
                ..
            } => {
                // Fields-only canonical body: `name: type,` with trailing comma,
                // 4-space indent. Methods and impls are never rendered here —
                // describe lists them in their own sections (rustdoc's shape).
                let generics = if generic_params.is_empty() {
                    String::new()
                } else {
                    format!("<{}>", generic_params.join(", "))
                };
                let member_strs: Vec<String> = fields
                    .iter()
                    .map(|(n, t)| format!("    {n}: {t},"))
                    .collect();

                if member_strs.is_empty() {
                    format!("class {name}{generics} {{}}")
                } else {
                    format!("class {name}{generics} {{\n{}\n}}", member_strs.join("\n"))
                }
            }
            TypeInfo::Interface { .. } => self.render_interface_block(None),
            TypeInfo::Enum { name, variants, .. } => {
                let variant_strs: Vec<String> =
                    variants.iter().map(|v| format!("    {v}")).collect();
                if variant_strs.is_empty() {
                    format!("enum {name} {{}}")
                } else {
                    format!("enum {name} {{\n{}\n}}", variant_strs.join("\n"))
                }
            }
            TypeInfo::TypeAlias {
                name, expansion, ..
            } => format!("type {name} = {expansion}"),
            TypeInfo::LocalVar {
                name, ty, is_let, ..
            } => {
                if *is_let {
                    format!("let {name}: {ty}")
                } else {
                    format!("{name}: {ty}")
                }
            }
            TypeInfo::Symbol { declaration, .. } => declaration.clone(),
            TypeInfo::Documentation { label, .. } => label.clone(),
            TypeInfo::OtherItem { name, kind } => format!("{kind} {name}"),
        }
    }
}

// ── type_at ───────────────────────────────────────────────────────────────────

/// Find structured type/signature info for the symbol at `offset` in `file`.
///
/// Regular function (not cached). The expensive work (`file_semantic_index`,
/// `function_signature`, `resolve_class_fields`, `infer_scope_types`) is
/// internally Salsa-cached.
///
/// Returns `None` if the cursor is not on an identifier, or if the name
/// cannot be resolved.
pub fn type_at(
    db: &dyn baml_compiler2_hir::Db,
    file: SourceFile,
    offset: TextSize,
) -> Option<TypeInfo> {
    // ── Step 1: find the token at the cursor ─────────────────────────────────
    let token = crate::syntax::find_token_at_offset(db, file, offset)?;
    let index = baml_parser::tree_index(db, file);

    if let Some(access) = crate::resolve::tuple_access_at(db, file, offset) {
        return Some(TypeInfo::Symbol {
            declaration: format!(
                "{}: {}",
                access.access,
                render::display_ty_for_file(db, file, &access.ty)
            ),
            owner: None,
            docstring: None,
        });
    }

    if let Some(info) = literal_type_info(&token, &index) {
        return Some(info);
    }

    if let Some(info) = builtin_type_info(db, &token) {
        return Some(info);
    }

    if let Some(info) = attribute_type_info(&token, &index) {
        return Some(info);
    }

    // Literal template text first: prose that happens to spell a keyword
    // (`for`, `in`) documents the template, not the keyword — and tagged
    // templates hover their driver function.
    if let Some(position) = crate::resolve::template_position_at(db, file, offset) {
        return match position {
            crate::resolve::TemplatePosition::Driver(func) => Some(type_info_for_definition(
                db,
                &render::Reader::of_file(db, file),
                DeclRef::Source(Definition::Function(func)),
            )),
            crate::resolve::TemplatePosition::DefaultText => Some(TypeInfo::Documentation {
                label: "template string".to_string(),
                detail: "Backtick template literal (BEP-049). `${…}` holes interpolate \
expressions, with `${for}`/`${if}` blocks for repetition and branching; the untagged \
form stringifies each value and produces a `string`."
                    .to_string(),
            }),
        };
    }

    // A contextual keyword (`type` in `let type`) is a keyword where it is
    // not a name: its token then belongs to the statement, not a `Name`.
    let as_keyword = token.kind().is_keyword()
        || (token.kind().is_contextual_keyword()
            && token
                .owner(&index)
                .is_none_or(|owner| owner.cast::<NameNode>().is_none()));
    if as_keyword {
        return keyword_type_info(token.text());
    }

    // Only WORD tokens can be names — but an operator token addresses its
    // dispatch method through the same layer as go-to-definition, so hover
    // and navigation provably agree on `+`/`<`/`[` too.
    if !token.is_ident() {
        let target = crate::resolve::symbol_at(db, file, offset)?;
        return target_type_info(db, file, target);
    }

    let name_text = token.text();
    let name = Name::new(name_text);

    if let Some(info) = generic_type_parameter_info_at(db, file, offset, &name) {
        return Some(info);
    }

    // Everything name-like goes through the one addressing layer, so hover
    // can never disagree with go-to-definition about what the cursor is on.
    // A name inference injects from the template driver's `body` callback
    // (`ctx`, `role` in prompts) has no binding at the use site: read it
    // from the driver's resolved signature when the addressing layer has
    // nothing.
    let Some(target) = crate::resolve::symbol_at(db, file, offset) else {
        return template_frame_param_info(db, file, offset, &name);
    };
    target_type_info(db, file, target)
}

/// Build `TypeInfo` for a resolved [`SymbolTarget`]. Every arm reads
/// recorded compiler data (firewall items, source maps, inference records) —
/// no span-equality matching, no name heuristics.
/// `cursor_file` is the file the hover is asked from: everything in the
/// answer is spelled as source in that file writes it, a served package's
/// rows (which have no file of their own) included.
fn target_type_info(
    db: &dyn baml_compiler2_hir::Db,
    cursor_file: SourceFile,
    target: crate::resolve::SymbolTarget<'_>,
) -> Option<TypeInfo> {
    use baml_compiler2_hir::loc::DeclRef;
    use baml_compiler2_hir_ty::extern_loc::{
        extern_class_row, extern_enum_row, extern_function_row, extern_interface_row,
    };

    use crate::resolve::SymbolTarget;

    let reader = render::Reader::of_file(db, cursor_file);

    match target {
        SymbolTarget::Item(def) => Some(type_info_for_definition(db, &reader, def)),
        SymbolTarget::Local {
            owner,
            owner_scope,
            binding,
        } => local_target_type_info(db, owner, owner_scope, binding),
        SymbolTarget::Field {
            class: DeclRef::Source(class),
            field_index,
        } => {
            let class_data = item_data::class_data(db, class);
            let field = class_data.fields.get(field_index)?;
            // Resolved field types (Salsa-cached), canonical — matching the
            // class hover body, spelled from the cursor_file's package (the class
            // may be another package's or namespace's); unresolved firewall
            // spelling as fallback.
            let ty = baml_compiler2_hir_ty::lower::resolve_class_fields(db, class)
                .iter()
                .find(|(name, _, _)| *name == field.name)
                .map(|(_, ty, _)| reader.display_addressable_ty(ty))
                .unwrap_or_else(|| render::display_type_ref(&class_data.type_refs, field.type_ref));
            // The owner is the class's own self type — the same subject-type
            // rule as methods, so generic owners anchor their params
            // (`user.Box<T>` above `item: T`).
            let self_ty = baml_compiler2_hir_ty::lower::class_self_ty(db, class);
            Some(TypeInfo::LocalVar {
                name: field.name.as_str().to_string(),
                ty,
                is_let: false,
                note: None,
                owner: Some(render::display_ty_canonical_for_file(
                    db,
                    cursor_file,
                    &self_ty,
                )),
            })
        }
        SymbolTarget::Variant {
            enum_loc: DeclRef::Source(enum_loc),
            variant_index,
        } => {
            let enum_data = item_data::enum_data(db, enum_loc);
            let variant = enum_data.variants.get(variant_index)?;
            // The member shape: `Active: Status` under a `user.Status` owner
            // fence, parallel to a field's `name: string` under its class.
            let qtn = baml_compiler2_hir_ty::lower::qualify_def(
                db,
                Definition::Enum(enum_loc),
                &enum_data.name,
            );
            Some(TypeInfo::Symbol {
                declaration: format!("{}: {}", variant.name.as_str(), enum_data.name.as_str()),
                owner: Some(render::addressable_path_for_file(db, cursor_file, &qtn)),
                docstring: variant.docstring.clone(),
            })
        }
        SymbolTarget::Method {
            func: DeclRef::Source(func),
        } => Some(TypeInfo::Symbol {
            declaration: resolved_function_sig_parts(db, func, None)
                .render_for(&reader, hover_sig_style()),
            owner: method_owner_path(db, cursor_file, func),
            docstring: item_data::function_data(db, func).docstring.clone(),
        }),
        SymbolTarget::AssociatedType { iface, assoc_index } => {
            let iface_data = item_data::interface_data(db, iface);
            let assoc = iface_data.associated_types.get(assoc_index)?;
            let declaration = render_associated_type(iface_data, assoc);
            let qtn = baml_compiler2_hir_ty::lower::qualify_def(
                db,
                Definition::Interface(iface),
                &iface_data.name,
            );
            Some(TypeInfo::Symbol {
                declaration,
                owner: Some(render::addressable_path_for_file(db, cursor_file, &qtn)),
                docstring: None,
            })
        }
        SymbolTarget::InterfaceField {
            iface: DeclRef::Source(iface),
            field_index,
        } => {
            let iface_data = item_data::interface_data(db, iface);
            let field = iface_data.fields.get(field_index)?;
            let qtn = baml_compiler2_hir_ty::lower::qualify_def(
                db,
                Definition::Interface(iface),
                &iface_data.name,
            );
            Some(TypeInfo::LocalVar {
                name: field.name.as_str().to_string(),
                ty: render::display_type_ref(&iface_data.type_refs, field.type_ref),
                is_let: false,
                note: None,
                owner: Some(render::addressable_path_for_file(db, cursor_file, &qtn)),
            })
        }
        // A served package's rows, read whole: the resolved signature or
        // field type and the owner, rendered as the source lane renders its
        // own. A callable row carries no docstring; a field row's rides
        // completion (a field hover has no docstring slot in either lane).
        SymbolTarget::Field {
            class: DeclRef::External(class),
            field_index,
        } => {
            let row = extern_class_row(db, class);
            let (name, ty, _) = row.body.fields().get(field_index)?;
            Some(TypeInfo::LocalVar {
                name: name.as_str().to_string(),
                ty: render::display_ty_canonical_for_file(db, cursor_file, ty),
                is_let: false,
                note: None,
                owner: Some(render::addressable_path_for_file(
                    db,
                    cursor_file,
                    class.head(db),
                )),
            })
        }
        SymbolTarget::Variant {
            enum_loc: DeclRef::External(enum_loc),
            variant_index,
        } => {
            let row = extern_enum_row(db, enum_loc);
            let variant = row.variants.get(variant_index)?;
            let head = enum_loc.head(db);
            Some(TypeInfo::Symbol {
                declaration: format!("{}: {}", variant.as_str(), head.name().as_str()),
                owner: Some(render::addressable_path_for_file(db, cursor_file, head)),
                docstring: None,
            })
        }
        SymbolTarget::Method {
            func: DeclRef::External(func),
        } => Some(TypeInfo::Symbol {
            declaration: FnSigParts::of_exported(extern_function_row(db, func)).render(
                db,
                cursor_file,
                hover_sig_style(),
            ),
            owner: extern_owner_path(db, cursor_file, func),
            docstring: None,
        }),
        SymbolTarget::InterfaceField {
            iface: DeclRef::External(iface),
            field_index,
        } => {
            let row = extern_interface_row(db, iface);
            let (name, ty, _) = row.fields.get(field_index)?;
            Some(TypeInfo::LocalVar {
                name: name.as_str().to_string(),
                ty: render::display_ty_canonical_for_file(db, cursor_file, ty),
                is_let: false,
                note: None,
                owner: Some(render::addressable_path_for_file(
                    db,
                    cursor_file,
                    iface.head(db),
                )),
            })
        }
    }
}

/// `TypeInfo::LocalVar` for a local binding, from inference records.
fn local_target_type_info(
    db: &dyn baml_compiler2_hir::Db,
    owner: baml_compiler2_hir::body::BodyOwnerId<'_>,
    owner_scope: baml_compiler2_hir::scope::FileScopeId,
    binding: baml_compiler2_hir::semantic_index::BindingId,
) -> Option<TypeInfo> {
    use baml_compiler2_hir::{body::BodyOwnerId, semantic_index::BindingKind};

    let file = owner.file(db);
    let index = baml_compiler2_hir::file_semantic_index(db, file);
    match binding.kind {
        BindingKind::Parameter(idx) => {
            // The declared type from the arena-backed signature data, so
            // generic arguments are preserved (`Lorem<int>`). A *lambda*
            // parameter's scope is not the function's own scope and its type
            // is not declared anywhere the firewall records — pending
            // inference support, it renders as the inference hole. A global
            // initializer declares no parameters, so every parameter in one
            // is a lambda's.
            let func = match owner {
                BodyOwnerId::Function(func) if binding.scope == owner_scope => func,
                _ => {
                    let bindings = &index.scope_bindings[binding.scope.index() as usize];
                    let (name, _) = bindings
                        .params
                        .iter()
                        .find(|(_, param_idx)| *param_idx == idx)?;
                    return Some(TypeInfo::LocalVar {
                        name: name.as_str().to_string(),
                        ty: render::PENDING_INFERENCE.to_string(),
                        is_let: false,
                        note: binding_effects_note(db, owner, binding, None),
                        owner: None,
                    });
                }
            };
            let data = item_data::function_data(db, func);
            let param = data.params.get(idx)?;
            let sig_ty = baml_compiler2_hir_ty::lower::function_signature(db, func)
                .params
                .get(idx)
                .map(|p| p.ty.clone());
            let ty = param
                .type_ref
                .map(|id| data.type_refs.display(id).to_string())
                .unwrap_or_else(|| {
                    if param.name.as_str() == "self" {
                        "Self".to_string()
                    } else {
                        render::MISSING_RETURN.to_string()
                    }
                });
            Some(TypeInfo::LocalVar {
                name: param.name.as_str().to_string(),
                ty,
                is_let: false,
                note: binding_effects_note(db, owner, binding, sig_ty.as_ref()),
                owner: None,
            })
        }
        BindingKind::Local(idx) => {
            let local = index.scope_bindings[binding.scope.index() as usize]
                .bindings
                .get(idx as usize)?;
            // `bind_pattern` is the per-name identity inference keys binding
            // types on; the ancestor-scope walk keeps `PatId` lookups inside
            // the use-site's own arena.
            let binding_ty =
                find_binding_ty_in_scopes(db, index, binding.scope, local.bind_pattern);
            let ty = binding_ty
                .as_ref()
                .map(|ty| render::display_ty_for_file(db, file, ty))
                .unwrap_or_else(|| render::PENDING_INFERENCE.to_string());
            Some(TypeInfo::LocalVar {
                name: local.name.as_str().to_string(),
                ty,
                is_let: true,
                note: binding_effects_note(db, owner, binding, binding_ty.as_ref()),
                owner: None,
            })
        }
    }
}

/// Hover on the head of a `@attr`/`@@attr`: the attribute's signature and
/// its language topic.
fn attribute_type_info(token: &TokenRef, index: &TreeIndex) -> Option<TypeInfo> {
    let tree = token.tree();
    let name = token.owner(index)?.cast::<NameNode>()?;
    let any = |id: &dyn AnyNodeIdOf| {
        id.any_node_id()
            .unwrap_or_else(|| unreachable!("a typed id is a node"))
    };
    let dotted = index.parent(any(&name))?.cast::<DottedName>()?;
    if tree.get(dotted).head != name {
        return None;
    }
    let attribute = index.parent(any(&dotted))?;
    let prefix = if attribute.cast::<Attribute>().is_some() {
        "@"
    } else if attribute.cast::<BlockAttr>().is_some() {
        "@@"
    } else {
        return None;
    };
    let spec = baml_base::schema_attribute_spec(token.text())?;
    let detail = baml_builtins2::language_topic(spec.name)?.summary.clone();
    Some(TypeInfo::Documentation {
        label: format!("{prefix}{}", spec.signature()),
        detail,
    })
}

/// Hover on a literal: its exact literal type and base type. Code inside a
/// `${…}` interpolation of a template is not a literal of the template.
fn literal_type_info(token: &TokenRef, index: &TreeIndex) -> Option<TypeInfo> {
    let (label, ty, detail) = match token.kind() {
        TokenKind::True | TokenKind::False => {
            (token.text().to_string(), "bool", "A boolean literal type.")
        }
        TokenKind::Null => (token.text().to_string(), "null", "The `null` literal type."),
        TokenKind::Integer => (
            token.text().to_string(),
            "int",
            "An exact `int` literal type.",
        ),
        TokenKind::Bigint => (
            token.text().to_string(),
            "bigint",
            "An exact arbitrary-precision `bigint` literal type.",
        ),
        TokenKind::Float => (
            token.text().to_string(),
            "float",
            "An exact `float` literal type.",
        ),
        kind if StringToken::KINDS.contains(kind) => {
            let owner = token.owner(index)?;
            if index
                .ancestors(owner)
                .any(|ancestor| ancestor.cast::<TemplateInterp>().is_some())
            {
                return None;
            }
            let label = token.text().to_string();
            let (ty, detail) =
                if matches!(kind, TokenKind::ByteString | TokenKind::UnclosedByteString) {
                    ("uint8array", "A byte-string literal type.")
                } else {
                    ("string", "An exact `string` literal type.")
                };
            return Some(TypeInfo::Documentation {
                label,
                detail: format!("{detail} Its base type is `{ty}`."),
            });
        }
        _ => return None,
    };
    Some(TypeInfo::Documentation {
        label,
        detail: format!("{detail} Its base type is `{ty}`."),
    })
}

fn builtin_type_info(db: &dyn baml_compiler2_hir::Db, token: &TokenRef) -> Option<TypeInfo> {
    let builtin = BuiltinTypeName::from_alias(token.text())?;
    let detail = match builtin {
        BuiltinTypeName::Primitive(_) => {
            let crate::listing::ResolvedTarget::Item(Definition::Class(class_loc)) =
                crate::listing::resolve_builtin_type_target(db, builtin.alias())?
            else {
                return None;
            };
            let data = baml_compiler2_hir::item_data::class_data(db, class_loc);
            first_docstring_paragraph(data.docstring.as_deref()?)?
        }
        BuiltinTypeName::Void | BuiltinTypeName::Never | BuiltinTypeName::Unknown => {
            baml_builtins2::language_topic(builtin.alias())?
                .summary
                .clone()
        }
        // `json` is a real type alias and follows ordinary semantic name
        // resolution below rather than being intercepted as an intrinsic.
        BuiltinTypeName::Json => return None,
    };
    Some(TypeInfo::Documentation {
        label: builtin.alias().to_string(),
        detail,
    })
}

fn keyword_type_info(keyword: &str) -> Option<TypeInfo> {
    let detail = baml_builtins2::language_topic(keyword)
        .map(|topic| topic.summary.clone())
        .or_else(|| {
            baml_builtins2::typescript_crosswalk_topic(keyword).map(|topic| topic.message.clone())
        })?;

    Some(TypeInfo::Documentation {
        label: keyword.to_string(),
        detail,
    })
}

/// The owner line of an item declared in `file`, read from `viewer`: the
/// package as the viewer's root namespace addresses it (`root` for its own,
/// its edge name for another, the display name for one it has no edge to)
/// followed by the item's namespace — the prefix the reader puts before the
/// item's name to address it.
fn owning_path(db: &dyn baml_compiler2_hir::Db, viewer: SourceRoot, file: SourceFile) -> String {
    let pkg = baml_compiler2_hir::file_package::file_package(db, file);
    owner_prefix(db, viewer, pkg.root, &pkg.namespace_path)
}

/// [`owning_path`] for a declaration by its head.
fn served_owning_path(
    db: &dyn baml_compiler2_hir::Db,
    viewer: SourceRoot,
    declared: &baml_type::DeclName,
) -> String {
    owner_prefix(db, viewer, declared.root(), declared.namespace())
}

fn owner_prefix(
    db: &dyn baml_compiler2_hir::Db,
    viewer: SourceRoot,
    root: SourceRoot,
    namespace: &[Name],
) -> String {
    let viewpoint = baml_compiler2_hir_ty::render::Viewpoint::user_facing(db, viewer);
    let package = viewpoint
        .package_prefix(root)
        .map_or_else(|| ROOT_SEGMENT.to_string(), std::borrow::Cow::into_owned);
    std::iter::once(package.as_str())
        .chain(namespace.iter().map(Name::as_str))
        .collect::<Vec<_>>()
        .join(".")
}

/// The owner line for a method: the subject type of its declaring container,
/// spelled the way the reader writes the receiver. The compiler's
/// [`item_data::method_owner`] names the container; `class_self_ty`'s builtin
/// bridging spells the companion classes structurally (`T[]`, `map<K, V>`,
/// `string`) with no per-class special case, an out-of-body `implements`
/// block spells its resolved for-target, and an interface default method
/// spells the interface's path — all as source in the reader's file writes
/// them.
fn method_owner_path(
    db: &dyn baml_compiler2_hir::Db,
    reader: SourceFile,
    func: baml_compiler2_hir::loc::FunctionLoc<'_>,
) -> Option<String> {
    use baml_compiler2_hir::item_data::MethodOwner;

    match item_data::method_owner(db, func)? {
        MethodOwner::Class(class) => {
            let self_ty = baml_compiler2_hir_ty::lower::class_self_ty(db, class);
            Some(render::display_ty_canonical_for_file(db, reader, &self_ty))
        }
        MethodOwner::Interface(iface) => {
            let name = &item_data::interface_data(db, iface).name;
            let qtn =
                baml_compiler2_hir_ty::lower::qualify_def(db, Definition::Interface(iface), name);
            Some(render::addressable_path_for_file(db, reader, &qtn))
        }
        MethodOwner::Impl(block) => {
            // `impl_facts` is `None` when the block's header does not resolve
            // to an interface — honest absence beats a wrong owner.
            let facts = baml_compiler2_hir_ty::impls::impl_facts(db, block).resolved()?;
            Some(render::display_ty_canonical_for_file(
                db,
                reader,
                &facts.for_ty_pattern.to_plain(),
            ))
        }
    }
}

/// The owner a served package's callable hovers under — the same shape
/// [`method_owner_path`] renders for source: a class method under the
/// class's own type (its declared generics as its params), an interface
/// method under the interface, an impl-provided method under the
/// IMPLEMENTOR (the impl's for-target), a free function under none.
fn extern_owner_path(
    db: &dyn baml_compiler2_hir::Db,
    reader: SourceFile,
    func: baml_compiler2_hir_ty::extern_loc::ExternFunctionLoc<'_>,
) -> Option<String> {
    use baml_compiler2_hir_ty::{
        callable::ExternalCallTarget,
        extern_loc::{ExternRowAddr, extern_impl_row},
        package_interface::mounted_type_row,
    };
    match func.addr(db) {
        ExternRowAddr::Declared(ExternalCallTarget::Free { .. }) => None,
        ExternRowAddr::Declared(ExternalCallTarget::Method { class, .. }) => {
            Some(render::display_ty_canonical_for_file(
                db,
                reader,
                &mounted_type_row(db, class)?.to_ty(),
            ))
        }
        ExternRowAddr::Declared(ExternalCallTarget::Interface { interface, .. }) => {
            Some(render::addressable_path_for_file(db, reader, interface))
        }
        ExternRowAddr::ImplProvided { .. } => {
            let block = func.impl_block(db)?;
            Some(render::display_ty_canonical_for_file(
                db,
                reader,
                &extern_impl_row(db, block).for_ty_pattern,
            ))
        }
    }
}

/// Hover for a template-frame name (`ctx`, `role`): the matching parameter
/// of the driver's `body` callback — the same signature slot inference
/// injects interpolation names from.
fn template_frame_param_info(
    db: &dyn baml_compiler2_hir::Db,
    file: SourceFile,
    offset: TextSize,
    name: &Name,
) -> Option<TypeInfo> {
    let driver = crate::resolve::template_driver_at(db, file, offset)?;
    let signature = baml_compiler2_hir_ty::lower::function_signature(db, driver);
    let body_param = signature.params.first()?;
    let baml_type::Ty::Function { params, .. } = &body_param.ty else {
        return None;
    };
    let param = params
        .iter()
        .find(|param| param.name.as_ref() == Some(name))?;
    Some(TypeInfo::LocalVar {
        name: name.as_str().to_string(),
        ty: render::display_ty_canonical_for_file(db, file, &param.ty),
        is_let: false,
        note: None,
        owner: None,
    })
}

fn first_docstring_paragraph(docstring: &str) -> Option<String> {
    let paragraph = docstring.split("\n\n").next()?.trim();
    (!paragraph.is_empty()).then(|| {
        paragraph
            .lines()
            .map(str::trim)
            .collect::<Vec<_>>()
            .join(" ")
    })
}

fn range_contains(range: TextRange, offset: TextSize) -> bool {
    range.contains(offset) || range.end() == offset
}

fn generic_type_parameter_info_at(
    db: &dyn baml_compiler2_hir::Db,
    file: SourceFile,
    offset: TextSize,
    name: &Name,
) -> Option<TypeInfo> {
    use baml_compiler2_hir::item_data;

    let mut candidates: Vec<(TextSize, String, Option<String>)> = Vec::new();

    for func_loc in item_data::file_functions(db, file) {
        let source_map = item_data::function_source_map(db, *func_loc);
        if !range_contains(source_map.span, offset) {
            continue;
        }
        let data = item_data::function_data(db, *func_loc);
        if let Some(declared) = data.generic_params.iter().find(|param| &param.name == name) {
            // The compiler's method→owner record, not a membership scan —
            // the same source the hover owner line reads.
            let origin = match item_data::method_owner(db, *func_loc) {
                Some(item_data::MethodOwner::Class(class)) => format!(
                    "method {}.{}",
                    item_data::class_data(db, class).name.as_str(),
                    data.name.as_str()
                ),
                Some(item_data::MethodOwner::Interface(iface)) => format!(
                    "method {}.{}",
                    item_data::interface_data(db, iface).name.as_str(),
                    data.name.as_str()
                ),
                Some(item_data::MethodOwner::Impl(block)) => {
                    let subject = baml_compiler2_hir_ty::impls::impl_facts(db, block)
                        .resolved()
                        .map(|facts| {
                            render::display_ty_canonical_for_file(
                                db,
                                file,
                                &facts.for_ty_pattern.to_plain(),
                            )
                        });
                    match subject {
                        Some(subject) => format!("method {}.{}", subject, data.name.as_str()),
                        None => format!("function {}", data.name.as_str()),
                    }
                }
                None => format!("function {}", data.name.as_str()),
            };
            let bound = render::render_generic_bounds(declared, &data.type_refs);
            candidates.push((source_map.span.len(), origin, bound));
        }
    }

    // Free `implements … for …` blocks declare their own generic frame
    // (`implement<T extends Compare> Sortable for T[]`); the header's params
    // are hoverable like any class/interface param.
    for impl_loc in item_data::file_impls(db, file) {
        let source_map = item_data::impl_block_source_map(db, *impl_loc);
        if !range_contains(source_map.span, offset) {
            continue;
        }
        let data = item_data::impl_block_data(db, *impl_loc);
        if let Some(declared) = data.generics.iter().find(|param| &param.name == name) {
            let subject = baml_compiler2_hir_ty::impls::impl_facts(db, *impl_loc)
                .resolved()
                .map_or_else(
                    || "implements".to_string(),
                    |facts| {
                        format!(
                            "implements for {}",
                            render::display_ty_canonical_for_file(
                                db,
                                file,
                                &facts.for_ty_pattern.to_plain()
                            )
                        )
                    },
                );
            candidates.push((
                source_map.span.len(),
                subject,
                render::render_generic_bounds(declared, &data.type_refs),
            ));
        }
    }

    for class_loc in item_data::file_classes(db, file) {
        let source_map = item_data::class_source_map(db, *class_loc);
        if !range_contains(source_map.span, offset) {
            continue;
        }
        let data = item_data::class_data(db, *class_loc);
        if let Some(declared) = data.generic_params.iter().find(|param| &param.name == name) {
            candidates.push((
                source_map.span.len(),
                format!("class {}", data.name.as_str()),
                render::render_generic_bounds(declared, &data.type_refs),
            ));
        }
    }

    for iface_loc in item_data::file_interfaces(db, file) {
        let source_map = item_data::interface_source_map(db, *iface_loc);
        if !range_contains(source_map.span, offset) {
            continue;
        }
        let data = item_data::interface_data(db, *iface_loc);
        for (method_idx, method) in data.required_methods.iter().enumerate() {
            let Some(method_source_map) = source_map.required_method_spans.get(method_idx) else {
                continue;
            };
            if !range_contains(method_source_map.span, offset) {
                continue;
            }
            if let Some(declared) = method
                .generic_params
                .iter()
                .find(|param| &param.name == name)
            {
                candidates.push((
                    method_source_map.span.len(),
                    format!("method {}.{}", data.name.as_str(), method.name.as_str()),
                    render::render_generic_bounds(declared, &data.type_refs),
                ));
            }
        }
        if let Some(declared) = data.generic_params.iter().find(|param| &param.name == name) {
            candidates.push((
                source_map.span.len(),
                format!("interface {}", data.name.as_str()),
                render::render_generic_bounds(declared, &data.type_refs),
            ));
        }
    }

    candidates.sort_by_key(|(span_len, _, _)| *span_len);
    let (_, origin, bound) = candidates.into_iter().next()?;
    let bound = bound
        .map(|bound| format!(" extends {bound}"))
        .unwrap_or_default();
    Some(TypeInfo::Documentation {
        label: format!("type parameter {}{bound}", name.as_str()),
        detail: format!("Declared by `{origin}`."),
    })
}

// ── type_info_for_definition ──────────────────────────────────────────────────

/// Build `TypeInfo` for a top-level item definition. `viewer` is the package
/// the reader is in: the addressable paths in the result are spelled from it.
pub fn type_info_for_definition(
    db: &dyn baml_compiler2_hir::Db,
    reader: &render::Reader<'_>,
    def: baml_compiler2_hir_ty::extern_loc::DefinitionRef<'_>,
) -> TypeInfo {
    match def {
        DeclRef::Source(def) => type_info_for_source_definition(db, reader, def),
        DeclRef::External(def) => type_info_for_served_definition(db, reader, def),
    }
}

fn type_info_for_source_definition(
    db: &dyn baml_compiler2_hir::Db,
    reader: &render::Reader<'_>,
    def: Definition<'_>,
) -> TypeInfo {
    match def {
        Definition::Function(func_loc) => {
            let file = func_loc.file(db);
            let pkg_info = baml_compiler2_hir::file_package::file_package(db, file);
            let pkg_id = pkg_info.root;
            let iface = baml_compiler2_hir_ty::package_interface::package_interface(db, pkg_id);
            let data = item_data::function_data(db, func_loc);

            let Some(exported) = iface.lookup_function(&pkg_info.namespace_path, &data.name) else {
                // Unresolved fallback, from the firewall signature. A missing
                // return annotation stays `None` (rendered `!error`); an
                // omitted `throws` stays `None` (the contract is inferred
                // from the body, which this data cannot see — rendered `_`).
                let params = data
                    .params
                    .iter()
                    .map(|param| FunctionParamInfo {
                        name: param.name.as_str().to_string(),
                        ty: param
                            .type_ref
                            .map(|id| render::display_type_ref(&data.type_refs, id))
                            .unwrap_or_else(|| render::MISSING_RETURN.to_string()),
                        optional: param.has_default,
                    })
                    .collect();
                return TypeInfo::Function {
                    name: data.name.as_str().to_string(),
                    params,
                    return_type: data
                        .return_type
                        .map(|id| render::display_type_ref(&data.type_refs, id)),
                    throws: data
                        .throws
                        .map(|id| render::display_type_ref(&data.type_refs, id)),
                    note: None,
                    owner: Some(owning_path(db, reader.viewer(), file)),
                    docstring: data.docstring.clone(),
                };
            };

            let params = exported
                .params
                .iter()
                .map(|param| FunctionParamInfo {
                    name: param
                        .name
                        .as_ref()
                        .map(|name| name.as_str().to_string())
                        .unwrap_or_else(|| "_".to_string()),
                    ty: display_surface_ty(reader, &param.ty),
                    optional: param.is_optional(),
                })
                .collect();
            let return_type = Some(display_surface_ty(reader, &exported.return_type));
            // The resolved contract always renders, `never` included: hover
            // states what the compiler checked, not what the source spelled.
            let throws = Some(display_surface_ty(reader, &exported.callable_throws));
            TypeInfo::Function {
                name: exported.name.as_str().to_string(),
                params,
                return_type,
                throws,
                note: join_notes(
                    callback_forwarding_note(exported),
                    Some(effects_note(db, func_loc)),
                ),
                owner: Some(owning_path(db, reader.viewer(), file)),
                docstring: data.docstring.clone(),
            }
        }

        Definition::Class(class_loc) => {
            let class_data = baml_compiler2_hir::item_data::class_data(db, class_loc);
            let class_name = class_data.name.as_str().to_string();

            // Use resolved field types (Salsa-cached), rendered canonically so
            // builtin companion classes collapse to their alias (`string`),
            // from the reader's package: the class may be another package's.
            let resolved = baml_compiler2_hir_ty::lower::resolve_class_fields(db, class_loc);
            let fields = resolved
                .iter()
                .map(|(field_name, ty, _attrs)| {
                    (
                        field_name.as_str().to_string(),
                        reader.display_addressable_ty(ty),
                    )
                })
                .collect();
            let qtn = baml_compiler2_hir_ty::lower::qualify_def(db, def, &class_data.name);
            let canonical_fqn = reader.addressable_path(&qtn);
            let methods = type_method_sigs(db, reader, def);

            let generic_params =
                render::render_generic_params(&class_data.generic_params, &class_data.type_refs);

            TypeInfo::Class {
                name: class_name,
                generic_params,
                fields,
                methods,
                docstring: class_data.docstring.clone(),
                canonical_fqn,
                owner: Some(owning_path(db, reader.viewer(), class_loc.file(db))),
            }
        }

        Definition::Enum(enum_loc) => {
            let enum_data = baml_compiler2_hir::item_data::enum_data(db, enum_loc);
            let variants = enum_data
                .variants
                .iter()
                .map(|v| v.name.as_str().to_string())
                .collect();
            let qtn = baml_compiler2_hir_ty::lower::qualify_def(db, def, &enum_data.name);
            TypeInfo::Enum {
                name: enum_data.name.as_str().to_string(),
                variants,
                methods: type_method_sigs(db, reader, def),
                canonical_fqn: reader.addressable_path(&qtn),
                owner: Some(owning_path(db, reader.viewer(), enum_loc.file(db))),
            }
        }

        Definition::Interface(iface_loc) => {
            let iface = baml_compiler2_hir::item_data::interface_data(db, iface_loc);
            let generic_params =
                render::render_generic_params(&iface.generic_params, &iface.type_refs);
            let requires = iface
                .requires
                .iter()
                .map(|&id| render::display_type_ref(&iface.type_refs, id))
                .collect();
            let associated_types = iface
                .associated_types
                .iter()
                .map(|assoc| render_associated_type(iface, assoc))
                .collect();
            let fields = iface
                .fields
                .iter()
                .map(|field| {
                    (
                        field.name.as_str().to_string(),
                        render::display_type_ref(&iface.type_refs, field.type_ref),
                    )
                })
                .collect();
            let (required_methods, default_methods) = interface_method_sigs(db, reader, iface_loc);
            let qtn = baml_compiler2_hir_ty::lower::qualify_def(db, def, &iface.name);
            TypeInfo::Interface {
                name: iface.name.as_str().to_string(),
                generic_params,
                requires,
                associated_types,
                fields,
                required_methods,
                default_methods,
                docstring: iface.docstring.clone(),
                owner: Some(owning_path(db, reader.viewer(), iface_loc.file(db))),
                canonical_fqn: reader.addressable_path(&qtn),
            }
        }

        Definition::TypeAlias(alias_loc) => {
            let alias_data = baml_compiler2_hir::item_data::type_alias_data(db, alias_loc);
            let alias_name = alias_data.name.as_str().to_string();

            // Use the resolved (lowered) type for display, spelled from the
            // reader's package.
            let resolved = baml_compiler2_hir_ty::lower::type_alias_value(db, alias_loc);
            let expansion = reader.display_ty(&resolved);

            TypeInfo::TypeAlias {
                name: alias_name,
                expansion,
                owner: Some(owning_path(db, reader.viewer(), alias_loc.file(db))),
            }
        }

        Definition::Let(loc) => {
            let data = baml_compiler2_hir::item_data::let_data(db, loc);
            let kind = match data.origin {
                baml_compiler2_ast::ast::LetOrigin::Client => "client",
                baml_compiler2_ast::ast::LetOrigin::Source
                | baml_compiler2_ast::ast::LetOrigin::TestFile
                | baml_compiler2_ast::ast::LetOrigin::TestList => "const",
            };
            // A global reads as the binding it is: its keyword, name, and the
            // one type every reader sees (the annotation, or the widened
            // initializer type).
            let declaration = match baml_compiler2_hir_ty::globals::global_value_type(db, loc) {
                Some(ty) => format!("{kind} {}: {}", data.name, reader.display_ty(&ty)),
                None => format!("{kind} {}", data.name),
            };
            TypeInfo::Symbol {
                declaration,
                owner: Some(owning_path(db, reader.viewer(), loc.file(db))),
                docstring: data.docstring.clone(),
            }
        }
    }
}

/// A describe row's type, spelled from the viewer's root namespace — the
/// same viewpoint as the row's owner line and its addressable path.
fn display_surface_ty(reader: &render::Reader<'_>, ty: &baml_type::Ty) -> String {
    reader.display_ty(ty)
}

/// Hover for a served package's row: the shapes a source definition renders
/// into, read off the exported row. There is no defining file to render
/// from, so every type is spelled addressably from the viewer's package
/// (`app.Widget`), and the owner is the defining package's spelling plus
/// the row's namespace. Rows carry no docstrings. A served enum's or class's
/// impl-provided methods are describe's business; hover lists the class's
/// own methods.
fn type_info_for_served_definition(
    db: &dyn baml_compiler2_hir::Db,
    reader: &render::Reader<'_>,
    def: baml_compiler2_hir_ty::extern_loc::ExternDefinition<'_>,
) -> TypeInfo {
    use baml_compiler2_hir_ty::extern_loc::{
        ExternDefinition, extern_class_row, extern_enum_row, extern_function_row,
        extern_interface_row,
    };

    let declared = def.declared_at(db);
    let owner = Some(served_owning_path(db, reader.viewer(), &declared));
    let display = |ty: &baml_type::Ty| reader.display_addressable_ty(ty);
    match def {
        ExternDefinition::Function(loc) => {
            let row = extern_function_row(db, loc);
            TypeInfo::Function {
                name: row.name.as_str().to_string(),
                params: row
                    .params
                    .iter()
                    .map(|param| FunctionParamInfo {
                        name: param
                            .name
                            .as_ref()
                            .map_or_else(|| "_".to_string(), |name| name.as_str().to_string()),
                        ty: display(&param.ty),
                        optional: param.is_optional(),
                    })
                    .collect(),
                return_type: Some(display(&row.return_type)),
                throws: Some(display(&row.callable_throws)),
                note: callback_forwarding_note(row),
                owner,
                docstring: None,
            }
        }
        ExternDefinition::Class(loc) => {
            let row = extern_class_row(db, loc);
            TypeInfo::Class {
                name: declared.name().as_str().to_string(),
                generic_params: row
                    .generic_params
                    .iter()
                    .map(|param| param.name().to_string())
                    .collect(),
                fields: row
                    .body
                    .fields()
                    .iter()
                    .map(|(name, ty, _attrs)| (name.as_str().to_string(), display(ty)))
                    .collect(),
                methods: row
                    .methods
                    .iter()
                    .map(|method| served_method_sig(reader, method, None))
                    .collect(),
                docstring: None,
                canonical_fqn: reader.addressable_path(&declared),
                owner,
            }
        }
        ExternDefinition::Enum(loc) => TypeInfo::Enum {
            name: declared.name().as_str().to_string(),
            variants: extern_enum_row(db, loc)
                .variants
                .iter()
                .map(|variant| variant.as_str().to_string())
                .collect(),
            methods: Vec::new(),
            canonical_fqn: reader.addressable_path(&declared),
            owner,
        },
        ExternDefinition::Interface(loc) => {
            let row = extern_interface_row(db, loc);
            let sigs =
                |methods: &[baml_compiler2_hir_ty::package_interface::ExportedFunction]| {
                    methods
                        .iter()
                        .map(|method| served_method_sig(reader, method, None))
                        .collect::<Vec<_>>()
                };
            TypeInfo::Interface {
                name: declared.name().as_str().to_string(),
                generic_params: row
                    .generic_params
                    .iter()
                    .map(|param| param.name().to_string())
                    .collect(),
                requires: row
                    .requires
                    .iter()
                    .map(|required| display(&required.to_ty()))
                    .collect(),
                associated_types: row
                    .associated_types
                    .iter()
                    .map(|assoc| {
                        let mut line = format!("type {}", assoc.name.as_str());
                        if let Some(bound) = &assoc.bound {
                            line.push_str(" extends ");
                            line.push_str(&display(&bound.to_ty()));
                        }
                        if let Some(default) = &assoc.default {
                            line.push_str(" = ");
                            line.push_str(&display(default));
                        }
                        line
                    })
                    .collect(),
                fields: row
                    .fields
                    .iter()
                    .map(|(name, ty, _attrs)| (name.as_str().to_string(), display(ty)))
                    .collect(),
                required_methods: sigs(row.required_methods),
                default_methods: sigs(row.default_methods),
                docstring: None,
                owner,
                canonical_fqn: reader.addressable_path(&declared),
            }
        }
        ExternDefinition::TypeAlias(loc) => TypeInfo::TypeAlias {
            name: declared.name().as_str().to_string(),
            expansion: display(&baml_compiler2_hir_ty::layout::alias_value(
                db,
                DeclRef::External(loc),
            )),
            owner,
        },
    }
}

/// A [`MethodSig`] for a served row's method, its signature spelled for the
/// reader.
fn served_method_sig(
    reader: &render::Reader<'_>,
    method: &ExportedFunction,
    implements: Option<String>,
) -> MethodSig {
    MethodSig {
        name: method.name.as_str().to_string(),
        signature: FnSigParts::of_exported(method).render_for(reader, method_sig_style()),
        is_instance: method.params.first().is_some_and(|param| {
            param
                .name
                .as_ref()
                .is_some_and(|name| name.as_str() == "self")
        }),
        implements,
    }
}

fn function_param_matches_effect_slot(
    ty: &baml_type::Ty,
    effect_param: &baml_type::ParamTy,
) -> bool {
    use baml_type::Ty;

    match ty {
        Ty::Function { throws, .. } => matches!(
            throws.as_ref(),
            Ty::TypeVar(param) if param == effect_param
        ),
        Ty::Union(members) => {
            let mut matched = false;
            for member in members {
                if matches!(member, Ty::Null) {
                    continue;
                }
                if !function_param_matches_effect_slot(member, effect_param) {
                    return false;
                }
                matched = true;
            }
            matched
        }
        _ => false,
    }
}

fn join_notes(a: Option<String>, b: Option<String>) -> Option<String> {
    match (a, b) {
        (Some(a), Some(b)) => Some(format!("{a}\n\n{b}")),
        (a, b) => a.or(b),
    }
}

/// BEP-91: what calling the function can do outside the engine.
fn effects_note(
    db: &dyn baml_compiler2_hir::Db,
    func: baml_compiler2_hir::loc::FunctionLoc<'_>,
) -> String {
    format!("effects: {}", effects_text(db, func))
}

/// What calling the function can do outside the engine: `FsRead`,
/// `whatever `cb` does`, `unknown`, `none`, ...
pub(crate) fn effects_text(
    db: &dyn baml_compiler2_hir::Db,
    func: baml_compiler2_hir::loc::FunctionLoc<'_>,
) -> String {
    let effects = baml_compiler2_hir_ty::effects::function_effects(db, func);
    render_effects(effects, None).unwrap_or_else(|| "none".to_string())
}

/// BEP-91: what calling whatever a local or parameter holds can do, when it
/// can hold a function and that says more than "whatever it holds".
fn binding_effects_note(
    db: &dyn baml_compiler2_hir::Db,
    owner: baml_compiler2_hir::body::BodyOwnerId<'_>,
    binding: baml_compiler2_hir::semantic_index::BindingId,
    ty: Option<&baml_type::Ty>,
) -> Option<String> {
    let analysis = baml_compiler2_hir_ty::effects::body_analysis(db, owner)?;
    let effects = analysis.bindings.get(&binding)?;
    let index = baml_compiler2_hir::file_semantic_index(db, owner.file(db));
    let own_name = match binding.kind {
        baml_compiler2_hir::semantic_index::BindingKind::Parameter(idx) => index
            .scope_bindings
            .get(binding.scope.index() as usize)?
            .params
            .iter()
            .find(|(_, i)| *i == idx)
            .map(|(name, _)| name.clone()),
        baml_compiler2_hir::semantic_index::BindingKind::Local(_) => None,
    };
    // A list, map or class can't be called; its value effect is what the
    // functions it holds do. An unknown type (a lambda parameter) reads as
    // callable.
    let label = if ty.is_none_or(|ty| is_callable(db, ty)) {
        "effects when called"
    } else {
        "effects of functions it holds"
    };
    Some(format!(
        "{label}: {}",
        render_effects(effects, own_name.as_ref())?
    ))
}

/// Whether a value of type `ty` is itself a function (optionally null), as
/// opposed to a container holding some.
fn is_callable(db: &dyn baml_compiler2_hir::Db, ty: &baml_type::Ty) -> bool {
    use baml_type::Ty;
    match ty {
        Ty::Function { .. } => true,
        Ty::Interface(name, ..) => name.is_lang_root_type(
            baml_compiler2_hir::package::lang_roots(db),
            baml_base::LangPackage::Reflect,
            "AnyFunction",
        ),
        Ty::Union(members) => members
            .iter()
            .all(|m| matches!(m, Ty::Null) || is_callable(db, m)),
        _ => false,
    }
}

/// The known tags, then each hole that names where the rest is decided (a
/// parameter, an interface method); if a hole says only that
/// the analysis cannot tell (an untraced function value, unseen code), all of
/// that is wrapped as `unknown (including …)`.
/// `None` when nothing is left (`skip_param`, a parameter's own variable,
/// says nothing about itself).
fn render_effects(
    effects: &baml_compiler2_hir_ty::effects::Effects<'_>,
    skip_param: Option<&baml_base::Name>,
) -> Option<String> {
    use baml_compiler2_ast::EffectTag;
    use baml_compiler2_hir_ty::effects::Hole;

    // `RustIo` says how a builtin runs, not what it touches.
    let mut parts: Vec<String> = effects
        .tags
        .iter()
        .filter(|tag| *tag != EffectTag::RustIo)
        .map(|tag| tag.name().to_string())
        .collect();
    let mut params = Vec::new();
    let mut methods = Vec::new();
    let mut unknown = false;
    for hole in &effects.holes {
        match hole {
            Hole::Param(name) if Some(name) == skip_param => {}
            Hole::Param(name) => params.push(format!("whatever `{name}` does")),
            Hole::InterfaceMethod { method, .. } | Hole::Dispatch(method) => {
                methods.push(format!("`{method}`"));
            }
            Hole::Indirect | Hole::Top => unknown = true,
        }
    }
    params.sort();
    if !methods.is_empty() {
        methods.sort();
        methods.dedup();
        params.push(format!("whatever {} implementations do", methods.join(", ")));
    }
    // After anything else, a hole adds to it: `FsRead, plus whatever …`.
    for phrase in params {
        if parts.is_empty() {
            parts.push(phrase);
        } else {
            parts.push(format!("plus {phrase}"));
        }
    }
    // `unknown` absorbs everything else, so what is known is only a floor:
    // `unknown (including FsRead, plus whatever `f` does)`.
    if unknown {
        return Some(if parts.is_empty() {
            "unknown".to_string()
        } else {
            format!("unknown (including {})", parts.join(", "))
        });
    }
    (!parts.is_empty()).then(|| parts.join(", "))
}

fn callback_forwarding_note(
    exported: &baml_compiler2_hir_ty::package_interface::ExportedFunction,
) -> Option<String> {
    use baml_type::Ty;

    let throws_facts =
        baml_compiler2_hir_ty::package_interface::flatten_ty_to_facts(&exported.callable_throws);
    let throw_fact_refs = throws_facts.iter().collect::<Vec<_>>();
    let [only_fact] = throw_fact_refs.as_slice() else {
        return None;
    };
    let Ty::TypeVar(effect_name) = only_fact else {
        return None;
    };
    if !baml_type::is_synthetic_effect_param(effect_name.name()) {
        return None;
    }

    let mut matching_params = exported
        .params
        .iter()
        .filter(|param| function_param_matches_effect_slot(&param.ty, effect_name))
        .filter_map(|param| param.name.as_ref())
        .collect::<Vec<_>>();

    if matching_params.len() == 1 {
        let callback_name = matching_params
            .pop()
            .unwrap_or_else(|| unreachable!("length checked to be exactly one above"));
        Some(format!(
            "Forwards whatever callback `{callback_name}` throws."
        ))
    } else {
        None
    }
}

// ── local_type_info ───────────────────────────────────────────────────────────

/// Search the use-site's ancestor-scope chain for the binding type of
/// `pat_id`.
///
/// `PatId`s are arena-local to a function/lambda body, so iterating *all*
/// scopes in the file can surface a wrong-arena hit if two bodies happen to
/// allocate the same `PatId` index. Walking ancestors only — Function or
/// Lambda scopes that enclose `from_scope` — restricts the lookup to
/// inferences whose binding maps were populated from the use-site's own
/// arena. Mirrors the structure already used by
/// `completions.rs::find_binding_ty_for_local`.
pub(crate) fn find_binding_ty_in_scopes(
    db: &dyn baml_compiler2_hir::Db,
    index: &baml_compiler2_hir::semantic_index::FileSemanticIndex<'_>,
    from_scope: baml_compiler2_hir::scope::FileScopeId,
    pat_id: baml_compiler2_ast::PatId,
) -> Option<baml_type::Ty> {
    for ancestor_id in index.ancestor_scopes(from_scope) {
        let scope_id = index.scope_ids[ancestor_id.index() as usize];
        let Some(inference) = baml_compiler2_hir_ty::ide::infer_for_scope(db, scope_id) else {
            continue;
        };
        if let Some(ty) = inference.type_of_pat.get(&pat_id) {
            return Some(ty.clone());
        }
    }
    None
}

// ── Signature construction ────────────────────────────────────────────────────

/// The hover declaration style: keyword + name + generics, full
/// type-reference spellings, builtin companions collapsed to their aliases.
fn hover_sig_style() -> SigStyle {
    SigStyle {
        keyword_and_name: true,
        hide_self_receiver: false,
        type_form: TypeForm::Full,
        canonical_resolved: true,
    }
}

/// The instance-completion style: like the method listing, but the `self`
/// receiver is dropped. A dot completion is offered on a value the reader
/// already wrote, so printing `self` would read as the UFCS form of the same
/// call rather than the one being written.
pub(crate) fn instance_completion_sig_style() -> SigStyle {
    SigStyle {
        hide_self_receiver: true,
        ..method_sig_style()
    }
}

/// The method-listing style (hover hint + describe): like hover, but
/// unresolved fallbacks use the brief type spelling — method lists are dense
/// and the resolved types carry the precision.
pub(crate) fn method_sig_style() -> SigStyle {
    SigStyle {
        keyword_and_name: true,
        hide_self_receiver: false,
        type_form: TypeForm::Brief,
        canonical_resolved: true,
    }
}

/// Signature parts for a function with each slot preferring the *resolved*
/// exported signature (params by position, return type, checked throws) and
/// falling back to the firewall type references. The one builder behind
/// hover and describe method signatures.
///
/// A `self` receiver stays bare (as written): the exported signature carries
/// its resolved type, but the reader spelled none.
pub fn resolved_function_sig_parts<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    func_loc: FunctionLoc<'db>,
    exported: Option<&'db ExportedFunction>,
) -> FnSigParts<'db> {
    let data = item_data::function_data(db, func_loc);
    let mut parts = FnSigParts::of_function_data(data);
    // An omitted `throws` on a bodied function is a real, inferred contract
    // (`callable_throws`: declared-else-body-inferred) — render it instead
    // of the `_` hole. Bodyless declarations keep the hole: their `throws`
    // is mandatory (E0170/E0151), and inventing `never` would hide the
    // incompleteness.
    if data.throws.is_none() && item_data::function_has_body(db, func_loc) {
        parts.throws = SigSlot::ResolvedOwned(
            baml_compiler2_hir_ty::callable::callable_throws(db, func_loc).0,
        );
    }
    let Some(exported) = exported else {
        return parts;
    };
    for (idx, param) in parts.params.iter_mut().enumerate() {
        if idx == 0 && param.name == "self" {
            continue;
        }
        if let Some(resolved) = exported.params.get(idx) {
            param.ty = Some(SigSlot::Resolved(&resolved.ty));
        }
    }
    parts.ret = SigSlot::Resolved(&exported.return_type);
    parts.throws = SigSlot::Resolved(&exported.callable_throws);
    parts
}

/// Instance + static method signatures for a class — the hover "has
/// methods?" hint and the describe renderers share this one enumeration.
///
/// Resolved param/return/throws types come from the package interface, which
/// lowers class methods 1:1 with `class_data.methods` (same order), so
/// positional indices line up.
/// One associated-type declaration line, sans indentation/terminator
/// (`type Item extends Bar = Baz`). Shared by the interface body block and
/// the associated-type hover.
pub(crate) fn render_associated_type(
    iface_data: &baml_compiler2_hir::item_data::InterfaceData<'_>,
    assoc: &baml_compiler2_hir::item_data::AssociatedTypeData,
) -> String {
    let mut line = format!("type {}", assoc.name.as_str());
    if let Some(bound) = assoc.bound {
        line.push_str(" extends ");
        line.push_str(&render::display_type_ref(&iface_data.type_refs, bound));
    }
    if let Some(default) = assoc.default {
        line.push_str(" = ");
        line.push_str(&render::display_type_ref(&iface_data.type_refs, default));
    }
    line
}

/// An interface's method signatures, split `(required, defaulted)` — the
/// hover renders signature-only methods ahead of default bodies.
fn interface_method_sigs(
    db: &dyn baml_compiler2_hir::Db,
    reader: &render::Reader<'_>,
    iface_loc: baml_compiler2_hir::loc::InterfaceLoc<'_>,
) -> (Vec<MethodSig>, Vec<MethodSig>) {
    let mut required = Vec::new();
    let mut defaulted = Vec::new();
    for &method_loc in &item_data::interface_data(db, iface_loc).methods {
        let method = item_data::function_data(db, method_loc);
        if method.metadata.is_language_internal {
            continue;
        }
        let sig = MethodSig {
            name: method.name.as_str().to_string(),
            signature: resolved_function_sig_parts(db, method_loc, None)
                .render_for(reader, method_sig_style()),
            is_instance: method
                .params
                .first()
                .is_some_and(|p| p.name.as_str() == "self"),
            // An interface's own members belong to no implements block.
            implements: None,
        };
        if item_data::function_has_body(db, method_loc) {
            defaulted.push(sig);
        } else {
            required.push(sig);
        }
    }
    (required, defaulted)
}

pub(crate) fn type_method_sigs(
    db: &dyn baml_compiler2_hir::Db,
    reader: &render::Reader<'_>,
    definition: Definition<'_>,
) -> Vec<MethodSig> {
    let surface = collect_type_surface(db, reader, definition);
    let sig = |m: CollectedMethod, implements: Option<String>| MethodSig {
        name: m.name,
        signature: m.signature,
        is_instance: m.is_instance,
        implements,
    };
    let mut out: Vec<MethodSig> = surface.inherent.into_iter().map(|m| sig(m, None)).collect();
    for imp in surface.impls {
        out.extend(
            imp.methods
                .into_iter()
                .map(|m| sig(m, Some(imp.label.clone()))),
        );
    }
    out
}

/// A method gathered from a class (inherent or implements-block), before
/// projecting into [`MethodSig`] (hover) or describe's `MethodRef`s.
pub(crate) struct CollectedMethod {
    pub(crate) name: String,
    pub(crate) signature: String,
    pub(crate) docstring: Option<String>,
    /// Where the method's definition lives; `None` for a method of a
    /// mounted or precompiled impl (a dependency's blanket impl applying to
    /// this class), which has no source in this database.
    pub(crate) location: Option<crate::describe::MemberLocation>,
    pub(crate) is_instance: bool,
}

/// A concrete type's whole member surface, structured as rustdoc structures
/// it: the type's INHERENT methods, then every impl that applies to it
/// ([`baml_compiler2_hir_ty::method_resolution::impls_of_type`]: in-body,
/// out-of-body in any file, blanket, mounted or precompiled — rustdoc parity)
/// with the methods that impl provides listed UNDER it. An impl's methods
/// belong to that instantiation and target — not every impl applies to every
/// type the declaration heads — so they never join the inherent list. THE
/// shared spine for [`type_method_sigs`] (hover) and describe's rows.
pub(crate) struct TypeSurface<'db> {
    pub(crate) inherent: Vec<CollectedMethod>,
    pub(crate) impls: Vec<CollectedImpl<'db>>,
}

/// One impl that applies to a described type — see [`TypeSurface`].
pub(crate) struct CollectedImpl<'db> {
    /// `implement<T …> <Head> for <Target>` in canonical spelling
    /// ([`render_impl_row`]).
    pub(crate) display: String,
    /// The impl's drill-in label ([`type_impl_label`]).
    pub(crate) label: String,
    /// The source block, when the impl has one in this database; `None`
    /// for a mounted or precompiled impl (a dependency's).
    pub(crate) block: Option<baml_compiler2_hir::loc::ImplLoc<'db>>,
    /// The impl's associated-type bindings, `(name, canonical type)`.
    pub(crate) associated_types: Vec<(String, String)>,
    /// The impl's field links, `(interface field, class field)` — a source
    /// block's only; a dependency's impl exports none.
    pub(crate) field_links: Vec<(String, String)>,
    /// The methods the impl provides, in declaration order (resolved
    /// canonical signatures); an adopted default is not provided.
    pub(crate) methods: Vec<CollectedMethod>,
}

/// Collect a concrete type's member surface (resolved canonical signatures),
/// skipping language-internal plumbing. Empty for a declaration that is no
/// concrete type.
pub(crate) fn collect_type_surface<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    reader: &render::Reader<'_>,
    definition: Definition<'db>,
) -> TypeSurface<'db> {
    use baml_compiler2_hir_ty::package_interface::ExportedType;

    let file = definition.file(db);

    // A source method: signature from its item (resolved slots from the
    // export), spelled from the reader's package, docstring, and its own
    // definition site — which for an out-of-body impl may be another file
    // than the type's.
    let collect_source = |method_loc: baml_compiler2_hir::loc::FunctionLoc<'_>,
                          ef: Option<&ExportedFunction>|
     -> CollectedMethod {
        let m = item_data::function_data(db, method_loc);
        let is_instance = m.params.first().is_some_and(|p| p.name.as_str() == "self");
        let signature =
            resolved_function_sig_parts(db, method_loc, ef).render_for(reader, method_sig_style());
        let docstring = m
            .docstring
            .as_ref()
            .map(|d| d.lines().next().unwrap_or("").to_string());
        let method_file = method_loc.file(db);
        CollectedMethod {
            name: m.name.as_str().to_string(),
            signature,
            docstring,
            location: Some(crate::describe::MemberLocation {
                file: method_file,
                file_path: method_file.path(db).display().to_string(),
                item_range: item_data::function_source_map(db, method_loc).span,
            }),
            is_instance,
        }
    };

    // The inherent tier: a class's own methods. Resolved param/return/throws
    // types come from the package interface, which lowers class methods 1:1
    // with `class_data.methods` (same order, including auto-derived entries),
    // so positional indices line up. Enums declare no inherent methods.
    let mut inherent = Vec::new();
    if let Definition::Class(class_loc) = definition {
        let class_data = item_data::class_data(db, class_loc);
        let pkg_info = baml_compiler2_hir::file_package::file_package(db, file);
        let pkg_id = pkg_info.root;
        let iface = baml_compiler2_hir_ty::package_interface::package_interface(db, pkg_id);
        let exported = iface
            .lookup_type(&pkg_info.namespace_path, &class_data.name)
            .and_then(|t| match t {
                ExportedType::Class { methods, .. } => Some(methods),
                ExportedType::Enum { .. }
                | ExportedType::Interface { .. }
                | ExportedType::TypeAlias { .. } => None,
            });
        for (idx, &method_loc) in class_data.methods.iter().enumerate() {
            let m = item_data::function_data(db, method_loc);
            if m.metadata.is_language_internal {
                continue;
            }
            let ef = exported.and_then(|ms| exported_method(ms, idx, &m.name));
            inherent.push(collect_source(method_loc, ef));
        }
    }

    let impls = type_impls(db, reader, definition)
        .into_iter()
        .map(|imp| CollectedImpl {
            display: imp.display,
            label: imp.label,
            block: imp.block,
            associated_types: imp.associated_types,
            field_links: imp.field_links,
            methods: imp
                .methods
                .into_iter()
                .map(|func| match func {
                    baml_compiler2_hir::loc::DeclRef::Source(method) => {
                        collect_source(method, impl_method_row(db, func))
                    }
                    // A mounted/precompiled impl's method: fully resolved
                    // signature, no docstring and no source to point at.
                    baml_compiler2_hir::loc::DeclRef::External(method) => {
                        let exported =
                            baml_compiler2_hir_ty::extern_loc::extern_function_row(db, method);
                        CollectedMethod {
                            name: exported.name.as_str().to_string(),
                            signature: render::FnSigParts::of_exported(exported)
                                .render_for(reader, method_sig_style()),
                            docstring: None,
                            location: None,
                            is_instance:
                                baml_compiler2_hir_ty::package_interface::exported_takes_self(
                                    exported,
                                ),
                        }
                    }
                })
                .collect(),
        })
        .collect();

    TypeSurface { inherent, impls }
}

/// An impl's head with its instantiation — the interface's SHORT name plus
/// written generic arguments and associated-type pins (`Multiply<int>`,
/// `Iterator<Item = int>`). This is the display half of the impl's coherence
/// identity (the constraint set stays off the label, per the keys/display
/// split): it is what tells same-head impls of one class apart, so listings
/// and drill-ins label impl-tier methods with it.
pub(crate) fn render_impl_head(
    reader: &render::Reader<'_>,
    interface: &baml_type::interned::ClosedInterface,
) -> String {
    let iface = interface.to_plain();
    let mut head = iface.name.name().as_str().to_string();
    let mut args: Vec<String> = iface
        .generics
        .iter()
        .map(|ty| reader.display_addressable_ty(ty))
        .collect();
    args.extend(
        iface
            .associated_types
            .iter()
            .map(|(name, ty)| format!("{} = {}", name.as_str(), reader.display_addressable_ty(ty))),
    );
    if !args.is_empty() {
        head.push('<');
        head.push_str(&args.join(", "));
        head.push('>');
    }
    head
}

/// An impl's for-target in the canonical owner spelling (`int`, `T[]`,
/// `user.Foo`, or a bare `T` for a blanket impl).
pub(crate) fn render_impl_target(
    reader: &render::Reader<'_>,
    for_ty: &baml_type::interned::ClosedTy,
) -> String {
    reader.display_addressable_ty(&for_ty.to_plain())
}

/// The label a drill-in carries for an impl's method: the head alone when
/// the impl is FOR this type (`Scale<int>`), the head with its for-pattern
/// otherwise (`Concrete for T` — a blanket or pattern impl the type merely
/// falls under).
pub(crate) fn type_impl_label(
    reader: &render::Reader<'_>,
    self_ty: &baml_type::Ty,
    resolved: &baml_compiler2_hir_ty::impls::ResolvedImpl<'_>,
) -> String {
    let head = render_impl_head(reader, resolved.facts.interface());
    if impl_is_for_type(self_ty, resolved) {
        head
    } else {
        format!(
            "{head} for {}",
            render_impl_target(reader, resolved.facts.for_ty_pattern())
        )
    }
}

/// `implement<T extends B, …> <Head> for <Target>`: the impl header in
/// canonical spelling — its generic context first (with bounds, as written),
/// then the head with its instantiation ([`render_impl_head`] — the SAME
/// label drill-ins carry) and the for-target in the canonical owner spelling
/// (`int`, `T[]`, `user.Foo`). The head keeps its SHORT name deliberately —
/// under an interface every row names it, under a type the variation a
/// reader scans for is the context, the instantiation and the target.
pub(crate) fn render_impl_row(
    reader: &render::Reader<'_>,
    generic_params: &[(
        baml_type::ParamTy,
        Vec<baml_type::interned::ClosedInterface>,
    )],
    interface: &baml_type::interned::ClosedInterface,
    for_ty: &baml_type::interned::ClosedTy,
) -> String {
    let mut row = String::from("implement");
    if !generic_params.is_empty() {
        let params: Vec<String> = generic_params
            .iter()
            .map(|(param, bounds)| {
                let mut spelled = param.name().to_string();
                if !bounds.is_empty() {
                    spelled.push_str(" extends ");
                    spelled.push_str(
                        &bounds
                            .iter()
                            .map(|bound| render_impl_head(reader, bound))
                            .collect::<Vec<_>>()
                            .join(" & "),
                    );
                }
                spelled
            })
            .collect();
        row.push('<');
        row.push_str(&params.join(", "));
        row.push('>');
    }
    row.push(' ');
    row.push_str(&render_impl_head(reader, interface));
    row.push_str(" for ");
    row.push_str(&render_impl_target(reader, for_ty));
    row
}

/// Whether `resolved` is an impl OF the described type — its for-pattern
/// has the type's head: a class or enum by name, a builtin by kind (so the
/// `baml.Array<T>` carrier, whose self type is `T[]`, owns
/// `implements<T> … for T[]`) — as opposed to a blanket or pattern impl the
/// type merely falls under.
pub(crate) fn impl_is_for_type(
    self_ty: &baml_type::Ty,
    resolved: &baml_compiler2_hir_ty::impls::ResolvedImpl<'_>,
) -> bool {
    use baml_type::Ty;
    match (&resolved.facts.for_ty_pattern().to_plain(), self_ty) {
        (Ty::Class(pattern, ..), Ty::Class(own, ..)) | (Ty::Enum(pattern), Ty::Enum(own)) => {
            pattern == own
        }
        (Ty::Class(..) | Ty::Enum(..), _) | (_, Ty::Class(..) | Ty::Enum(..)) => false,
        // Builtins: the same kind of type (`T[]` for `int[]`, `string` for
        // `string`); a builtin has no name to compare and its head IS its kind.
        (pattern, own) => std::mem::discriminant(pattern) == std::mem::discriminant(own),
    }
}

/// The exported descriptor of an impl-provided method, wherever its body
/// lives: a served package's row itself; a source method's row from its own
/// package's interface, paired through the impl's coherence identity
/// (interface instantiation + for-target + constraint set — the ONE
/// identity an exported impl row is addressed by, so this cannot drift from
/// it). `None` on mid-edit skew, when the interface has not caught up with
/// the source.
pub(crate) fn impl_method_row<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    func: baml_compiler2_hir_ty::extern_loc::FunctionRef<'db>,
) -> Option<&'db ExportedFunction> {
    use baml_compiler2_hir::{item_data::MethodOwner, loc::DeclRef};
    use baml_compiler2_hir_ty::{
        extern_loc::{exported_impl_identity, extern_function_row, impl_identity},
        impls::{ResolvedImplFacts, impl_facts},
    };

    match func {
        DeclRef::External(func) => Some(extern_function_row(db, func)),
        DeclRef::Source(method) => {
            let MethodOwner::Impl(block) = item_data::method_owner(db, method)? else {
                return None;
            };
            let facts = impl_facts(db, block).resolved()?;
            let identity = impl_identity(&ResolvedImplFacts::Source { block, facts });
            let root = baml_compiler2_hir::file_package::file_package(db, block.file(db)).root;
            let name = &item_data::function_data(db, method).name;
            baml_compiler2_hir_ty::package_interface::package_interface(db, root)
                .impls
                .iter()
                .find(|row| exported_impl_identity(row) == identity)?
                .methods
                .iter()
                .find(|exported| exported.name == *name)
        }
    }
}

/// One impl that applies to a concrete type declaration, with the methods it
/// provides — see [`type_impls`].
pub(crate) struct TypeImpl<'db> {
    /// [`render_impl_row`] of the impl header.
    pub(crate) display: String,
    /// [`type_impl_label`].
    pub(crate) label: String,
    /// The source block; `None` for a mounted or precompiled impl.
    pub(crate) block: Option<baml_compiler2_hir::loc::ImplLoc<'db>>,
    /// The impl's associated-type bindings, `(name, canonical type)` — what
    /// the block binds, rendered from the resolved facts so a dependency's
    /// impl answers too.
    pub(crate) associated_types: Vec<(String, String)>,
    /// The impl's field links, `(interface field, class field)`; a source
    /// block's only.
    pub(crate) field_links: Vec<(String, String)>,
    /// The provided methods in declaration order, wherever their bodies
    /// live; [`impl_method_row`] reads each one's exported descriptor.
    pub(crate) methods: Vec<baml_compiler2_hir_ty::extern_loc::FunctionRef<'db>>,
}

/// Every impl that applies to a concrete type declaration, impls OF the type
/// first (in-body or out-of-body, any file), then the blanket/pattern impls
/// it falls under — rustdoc's "Trait Implementations" then "Blanket
/// Implementations" order — each with the methods it provides. The set is
/// `impls_of_type`, the one completion enumerates from too. A source method
/// is paired with its exported descriptor by the impl's coherence identity
/// (interface instantiation + for-target + constraint set); a
/// mounted/precompiled method IS its descriptor. Empty for a declaration
/// that is no concrete type.
pub(crate) fn type_impls<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    reader: &render::Reader<'_>,
    definition: Definition<'db>,
) -> Vec<TypeImpl<'db>> {
    use baml_compiler2_hir::loc::DeclRef;
    use baml_compiler2_hir_ty::impls::ResolvedImplFacts;

    let Some(self_ty) = baml_compiler2_hir_ty::lower::declaration_self_ty(db, definition) else {
        return Vec::new();
    };
    let (own, other): (Vec<_>, Vec<_>) =
        baml_compiler2_hir_ty::method_resolution::impls_of_type(db, reader.viewer(), &self_ty)
            .into_iter()
            .partition(|resolved| impl_is_for_type(&self_ty, resolved));

    own.into_iter()
        .chain(other)
        .map(|resolved| {
            let display = render_impl_row(
                reader,
                resolved.facts.generic_params(),
                resolved.facts.interface(),
                resolved.facts.for_ty_pattern(),
            );
            let label = type_impl_label(reader, &self_ty, &resolved);
            let associated_types = resolved
                .facts
                .associated_types()
                .iter()
                .map(|(name, ty)| {
                    (
                        name.as_str().to_string(),
                        reader.display_addressable_ty(&ty.to_plain()),
                    )
                })
                .collect();
            let (block, field_links, methods) = match &resolved.facts {
                ResolvedImplFacts::Source { block, facts } => {
                    let methods = facts
                        .methods
                        .iter()
                        .copied()
                        .filter(|&method_loc| {
                            !item_data::function_data(db, method_loc)
                                .metadata
                                .is_language_internal
                        })
                        .map(DeclRef::Source)
                        .collect();
                    (Some(*block), impl_field_links(db, *block), methods)
                }
                ResolvedImplFacts::External { block, .. } => {
                    (None, Vec::new(), exported_bodies(db, *block))
                }
            };
            TypeImpl {
                display,
                label,
                block,
                associated_types,
                field_links,
                methods,
            }
        })
        .collect()
}

/// A source impl block's field links, `(interface field, class field)`.
pub(crate) fn impl_field_links(
    db: &dyn baml_compiler2_hir::Db,
    block: baml_compiler2_hir::loc::ImplLoc<'_>,
) -> Vec<(String, String)> {
    item_data::impl_block_data(db, block)
        .field_links
        .iter()
        .map(|link| {
            (
                link.interface_field.as_str().to_string(),
                link.class_field.as_str().to_string(),
            )
        })
        .collect()
}

/// The bodies of an external impl: each provided method's row identity.
fn exported_bodies<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    block: baml_compiler2_hir_ty::extern_loc::ExternImplLoc<'db>,
) -> Vec<baml_compiler2_hir_ty::extern_loc::FunctionRef<'db>> {
    use baml_compiler2_hir::loc::DeclRef;
    use baml_compiler2_hir_ty::extern_loc::{extern_impl_method, extern_impl_row};
    extern_impl_row(db, block)
        .methods
        .iter()
        .map(|exported| {
            DeclRef::External(
                extern_impl_method(db, block, &exported.name)
                    .unwrap_or_else(|| unreachable!("a provided row of the block mints")),
            )
        })
        .collect()
}

/// The exported signature lowered from the method at `idx`, when the
/// positional row matches by name (mid-edit the two lists can skew).
pub(crate) fn exported_method<'db>(
    methods: &'db [ExportedFunction],
    idx: usize,
    name: &Name,
) -> Option<&'db ExportedFunction> {
    methods
        .get(idx)
        .filter(|ef| ef.name.as_str() == name.as_str())
}

#[cfg(test)]
mod tests {
    use super::{TypeInfo, type_at};
    use crate::test_support::CursorTest;

    /// The `TypeInfo` at the fixture cursor, or a panic with context.
    fn info_at(test: &CursorTest) -> TypeInfo {
        type_at(&test.db, test.cursor.file, test.cursor.offset)
            .unwrap_or_else(|| panic!("expected type info at the fixture cursor"))
    }

    #[test]
    fn let_type_keyword_hover_documents_let_type() {
        let test = CursorTest::new(
            "interface Named { name string }\nfunction f(t: reflect.Type) -> string {\n  let ty<[CURSOR]pe T extends Named = t;\n  \"x\"\n}\n",
        );
        let TypeInfo::Documentation { label, detail } = info_at(&test) else {
            panic!("the `type` keyword hovers as documentation");
        };
        assert_eq!(label, "type");
        let topic = baml_builtins2::language_topic("type").expect("the `type` keyword topic");
        assert_eq!(detail, topic.summary);
        assert!(
            topic
                .syntax
                .as_deref()
                .is_some_and(|syntax| syntax.contains("let type T = t;")),
            "the keyword docs show the `let type` spelling: {topic:?}"
        );
    }

    #[test]
    fn a_bounded_let_type_value_reaches_the_bound_member() {
        let test = CursorTest::new(
            "interface Named { name string }\nfunction f(t: reflect.Type) -> string {\n  let type T extends Named = t else { return \"\" };\n  let v = baml.json.to<T>({});\n  v.na<[CURSOR]me\n}\n",
        );
        assert_eq!(info_at(&test).to_describe_block(), "name: string");
    }

    #[test]
    fn schema_attribute_hover_only_documents_the_attribute_name() {
        let name = CursorTest::new(
            r#"class Example {
  value string @descrip<[CURSOR]tion("Displayed value")
}"#,
        );
        let TypeInfo::Documentation { label, .. } = info_at(&name) else {
            panic!("attribute name hovers as documentation");
        };
        assert!(label.contains(r#"@description("text")"#));

        let argument = CursorTest::new(
            r#"class Example {
  value string @description("Displayed <[CURSOR]value")
}"#,
        );
        let block = info_at(&argument).to_describe_block();
        assert!(!block.contains(r#"@description("text")"#));
    }

    #[test]
    fn builtin_type_hover_uses_stdlib_docstring() {
        let test = CursorTest::new(
            r#"class Example {
  value i<[CURSOR]nt
}"#,
        );
        let TypeInfo::Documentation { detail, .. } = info_at(&test) else {
            panic!("builtin type hovers as documentation");
        };
        assert!(detail.contains("A 64-bit signed integer"));
        assert!(!detail.contains("with checked arithmetic"));
    }

    #[test]
    fn intrinsic_type_hover_uses_language_topic() {
        let test = CursorTest::new(
            r#"function stop() -> ne<[CURSOR]ver {
  throw "stop"
}"#,
        );
        let TypeInfo::Documentation { detail, .. } = info_at(&test) else {
            panic!("intrinsic type hovers as documentation");
        };
        assert!(detail.contains("The bottom type of an expression that never returns normally."));
    }

    #[test]
    fn function_info_uses_resolved_callback_surface() {
        let test = CursorTest::new(
            r#"function <[CURSOR]forward(cb: (x: int) -> int) -> int {
  return cb(1)
}"#,
        );

        let info = info_at(&test);
        let block = info.to_describe_block();
        assert!(
            block.contains(
                "function forward(cb: (x: int) -> int throws callback) -> int throws callback"
            ),
            "expected resolved callback throws surface, got:\n{block}"
        );
        let TypeInfo::Function { note, .. } = info else {
            panic!("function info expected");
        };
        assert_eq!(
            note.as_deref(),
            Some("Forwards whatever callback `cb` throws.\n\neffects: whatever `cb` does")
        );
    }

    #[test]
    fn function_info_shows_inferred_effects() {
        let test = CursorTest::new(
            r#"function <[CURSOR]load(path: string) -> string {
  baml.io.println(path);
  baml.fs.read(path)
}"#,
        );
        let TypeInfo::Function { note, .. } = info_at(&test) else {
            panic!("function info expected");
        };
        assert_eq!(note.as_deref(), Some("effects: FsRead, Console"));
    }

    #[test]
    fn function_info_reads_a_call_through_call_any_as_the_function_called() {
        let test = CursorTest::new(
            r#"function read_something() -> string { baml.fs.read("x") catch (e) { _ => "" } }
function <[CURSOR]xxx() -> int {
    let tools = [read_something];
    tools.push(() -> { baml.http.fetch("http://x") catch (e) { _ => null }; "" });
    reflect.call_any(tools[0], {}) catch (e) { _ => null };
    0
}"#,
        );
        let TypeInfo::Function { note, .. } = info_at(&test) else {
            panic!("function info expected");
        };
        assert_eq!(note.as_deref(), Some("effects: FsRead, Net"));
    }

    #[test]
    fn function_info_adds_holes_to_known_effects_with_plus() {
        let test = CursorTest::new(
            r#"function <[CURSOR]run(f: () -> int) -> int {
  baml.io.println("x");
  f()
}"#,
        );
        let TypeInfo::Function { note, .. } = info_at(&test) else {
            panic!("function info expected");
        };
        assert_eq!(
            note.as_deref(),
            Some("Forwards whatever callback `f` throws.\n\neffects: Console, plus whatever `f` does")
        );
    }

    #[test]
    fn local_info_shows_what_calling_its_value_does() {
        let test = CursorTest::new(
            r#"function fa() -> string { "a" }
function read_something() -> string { baml.fs.read("x") catch (e) { _ => "" } }
function main() -> string {
    let fs = [fa, read_something];
    let <[CURSOR]x = fs[0];
    x()
}"#,
        );
        let TypeInfo::LocalVar { note, .. } = info_at(&test) else {
            panic!("local info expected");
        };
        assert_eq!(note.as_deref(), Some("effects when called: FsRead"));
    }

    #[test]
    fn local_info_wraps_known_effects_in_unknown() {
        let test = CursorTest::new(
            r#"function read_something() -> string { baml.fs.read("x") catch (e) { _ => "" } }
function main(tools: reflect.AnyFunction[]) -> int {
    let <[CURSOR]my_tools: reflect.AnyFunction[] = [read_something];
    tools.for_each((x) -> { my_tools.push(x); });
    0
}"#,
        );
        let TypeInfo::LocalVar { note, .. } = info_at(&test) else {
            panic!("local info expected");
        };
        assert_eq!(
            note.as_deref(),
            Some("effects of functions it holds: unknown (including FsRead)")
        );
    }

    #[test]
    fn function_info_states_resolved_never_throws_explicitly() {
        // The old renderer omitted `throws never`; the resolved contract now
        // always renders — hover states what the compiler checked.
        let test = CursorTest::new(
            r#"function <[CURSOR]plain(x: int) -> int {
  return x + 1
}"#,
        );

        let block = info_at(&test).to_describe_block();
        assert_eq!(block, "function plain(x: int) -> int throws never");
    }

    #[test]
    fn function_info_shows_inferred_throws_not_never() {
        // An omitted `throws` clause is an inferred contract: a body that
        // throws must surface the thrown type, never `throws never`.
        let test = CursorTest::new(
            r#"function <[CURSOR]risky() -> int {
  throw "boom"
}"#,
        );

        // The inferred contract is exact: the literal type `"boom"`, not a
        // widened `string`.
        let block = info_at(&test).to_describe_block();
        assert!(
            block.contains(r#"throws "boom""#),
            "inferred throw contract must render, got:\n{block}"
        );
        assert!(
            !block.contains("throws never"),
            "a throwing body can never surface `throws never`, got:\n{block}"
        );
    }

    #[test]
    fn function_info_shows_explicit_throws_surface() {
        let test = CursorTest::new(
            r#"function <[CURSOR]risky() -> int throws string {
  throw "boom"
}"#,
        );

        let block = info_at(&test).to_describe_block();
        assert!(
            block.contains("function risky() -> int throws string"),
            "expected explicit throws surface, got:\n{block}"
        );
    }

    #[test]
    fn function_info_shows_defaulted_params_as_optional() {
        let test = CursorTest::new(
            r#"function <[CURSOR]search(query: string, max_results: int = 10, filter: string? = null) -> int {
  return max_results
}"#,
        );

        let block = info_at(&test).to_describe_block();
        assert!(
            block.contains(
                "function search(query: string, max_results?: int, filter?: string | null) -> int"
            ),
            "expected defaulted params to render with optional markers, got:\n{block}"
        );
    }

    #[test]
    fn local_function_type_info_preserves_optional_param_markers() {
        let test = CursorTest::new(
            r#"function combine(x: int, a: int = 10, b: int = 100) -> int {
  return x + a + b
}

function main() -> int {
  let <[CURSOR]f: (x: int, b?: int) -> int = combine
  return f(1, b = 5)
}"#,
        );

        assert_eq!(
            info_at(&test).to_describe_block(),
            "let f: (x: int, b?: int) -> int throws never"
        );
    }

    #[test]
    fn local_var_info_for_for_loop_binding_uses_iterable_item_type() {
        let test = CursorTest::new(
            r#"function sum() -> int {
  let total = 0
  for (let <[CURSOR]x in [1, 2]) {
    total += x
  }
  return total
}"#,
        );

        assert_eq!(info_at(&test).to_describe_block(), "let x: int");
    }

    /// The body block is FIELDS ONLY: an impl — in-body or out-of-body, the
    /// syntax is not special — belongs to describe's implementations section,
    /// where it lists its bindings and methods (rustdoc's shape).
    #[test]
    fn class_info_block_is_fields_only_whatever_the_class_implements() {
        let test = CursorTest::new(
            r#"
interface Animal {
  function speak(self) -> string throws never
}

interface Decoder<Input> {
  type Output
  function decode(self, raw: Input) -> Self.Output throws never
}

class Dog<[CURSOR] {
  name: string
  implements Decoder<string> {
    type Output = int
    function decode(self, raw: string) -> Self.Output { return 1 }
  }
}

implements Animal for Dog {
  function speak(self) -> string { return self.name }
}
"#,
        );

        let block = info_at(&test).to_describe_block();
        assert_eq!(block, "class Dog {\n    name: string,\n}", "got:\n{block}");
    }

    #[test]
    fn class_info_carries_docstring_methods_and_fqn_but_a_fields_only_block() {
        let test = CursorTest::new(
            r#"/// Does foo things.
class Foo<[CURSOR] {
    bar int

    function greet(self) -> string {
        "hi"
    }
}"#,
        );

        let info = info_at(&test);
        let TypeInfo::Class {
            docstring,
            methods,
            canonical_fqn,
            ..
        } = &info
        else {
            panic!("class info expected");
        };
        // The LSP layer renders the describe hint and docstring fencing from
        // these fields; the data must be here, the presentation must not.
        assert_eq!(docstring.as_deref(), Some("Does foo things."));
        assert_eq!(canonical_fqn, "Foo");
        assert!(
            methods.iter().any(|m| m.name == "greet" && m.is_instance),
            "methods carry the describe hint, got: {methods:?}"
        );

        let block = info.to_describe_block();
        assert!(
            block.contains("bar: int,"),
            "expected field shape, got:\n{block}"
        );
        assert!(
            !block.contains("function greet"),
            "the body block is fields-only, got:\n{block}"
        );
    }

    #[test]
    fn class_info_without_methods_has_empty_method_list() {
        let test = CursorTest::new(
            r#"class Point<[CURSOR] {
    x int
    y int
}"#,
        );

        let info = info_at(&test);
        let TypeInfo::Class { methods, .. } = &info else {
            panic!("class info expected");
        };
        assert!(methods.is_empty());
        let block = info.to_describe_block();
        assert!(block.contains("x: int,") && block.contains("y: int,"));
    }

    /// Destructure a `TypeInfo::Symbol` or panic with context.
    fn symbol_parts(info: TypeInfo) -> (String, Option<String>, Option<String>) {
        let TypeInfo::Symbol {
            declaration,
            owner,
            docstring,
        } = info
        else {
            panic!("expected a Symbol hover, got: {info:?}");
        };
        (declaration, owner, docstring)
    }

    #[test]
    fn array_method_owner_is_the_companion_subject_type() {
        let test = CursorTest::new(
            r#"function example() -> int {
  let xs: int[] = [1, 2, 3];
  xs.a<[CURSOR]t(0);
  0
}"#,
        );
        let (declaration, owner, docstring) = symbol_parts(info_at(&test));
        assert_eq!(
            declaration,
            "function at(self, index: int) -> T? throws never"
        );
        assert_eq!(owner.as_deref(), Some("T[]"));
        assert!(
            docstring
                .as_deref()
                .is_some_and(|d| d.contains("Returns the element at")),
            "stdlib method docstring rides along, got: {docstring:?}"
        );
    }

    #[test]
    fn map_method_owner_is_the_companion_subject_type() {
        let test = CursorTest::new(
            r#"function example() -> int {
  let scores: map<string, int> = { "a": 1 };
  scores.ke<[CURSOR]ys();
  0
}"#,
        );
        let (declaration, owner, _) = symbol_parts(info_at(&test));
        assert_eq!(
            declaration,
            "function keys(self) -> root.iter.Iterator<Item = K, Error = never> throws never"
        );
        assert_eq!(owner.as_deref(), Some("map<K, V>"));
    }

    #[test]
    fn free_impl_method_owner_is_the_for_target() {
        // `sum` on `int[]` lives in stdlib's `implements Summable for int[]`:
        // the owner is the impl header's for-target, not a companion path.
        let test = CursorTest::new(
            r#"function example() -> int {
  let xs: int[] = [1, 2, 3];
  xs.su<[CURSOR]m()
}"#,
        );
        // (`sum`'s docstring sits on the `implements` block, not the
        // method — block docs are not folded onto members.)
        let (_, owner, _) = symbol_parts(info_at(&test));
        assert_eq!(owner.as_deref(), Some("int[]"));
    }

    #[test]
    fn blanket_impl_method_owner_keeps_the_impl_generics() {
        // `sort` comes from the blanket `implements Sortable for T[]`.
        let test = CursorTest::new(
            r#"function example() -> int[] {
  let xs: int[] = [3, 1, 2];
  xs.so<[CURSOR]rt()
}"#,
        );
        let (_, owner, _) = symbol_parts(info_at(&test));
        assert_eq!(owner.as_deref(), Some("T[]"));
    }

    #[test]
    fn class_method_owner_is_the_self_type_as_the_reader_writes_it() {
        let test = CursorTest::new(
            r#"class Widget {
    label string

    function describe_self(self) -> string {
        self.label
    }
}

function example(w: Widget) -> string {
    w.describe<[CURSOR]_self()
}"#,
        );
        let (_, owner, _) = symbol_parts(info_at(&test));
        assert_eq!(owner.as_deref(), Some("Widget"));
    }

    #[test]
    fn interface_default_method_owner_is_the_interface_path() {
        let test = CursorTest::new(
            r#"interface Greeter {
    /// Say hello.
    function greet(self) -> string throws never {
        "hi"
    }
}

class Widget {
    implements Greeter {}
}

function example(w: Widget) -> string {
    w.gre<[CURSOR]et()
}"#,
        );
        let (_, owner, docstring) = symbol_parts(info_at(&test));
        assert_eq!(owner.as_deref(), Some("Greeter"));
        assert_eq!(docstring.as_deref(), Some("Say hello."));
    }

    #[test]
    fn variant_hover_is_a_member_under_its_enum_owner() {
        let test = CursorTest::new(
            r#"enum Status {
    Active
    Inactive
}

function example() -> Status {
    Status.Act<[CURSOR]ive
}"#,
        );
        let (declaration, owner, _) = symbol_parts(info_at(&test));
        assert_eq!(declaration, "Active: Status");
        assert_eq!(owner.as_deref(), Some("Status"));
    }

    #[test]
    fn free_impl_header_generic_param_hovers_with_its_subject() {
        let test = CursorTest::new(
            r#"interface Wrap {
    function describe_wrapped(self) -> string throws never
}

implements<El<[CURSOR]em extends Wrap> Wrap for Elem[] {
    function describe_wrapped(self) -> string throws never {
        "many"
    }
}"#,
        );
        let TypeInfo::Documentation { label, detail } = info_at(&test) else {
            panic!("generic params hover as documentation");
        };
        assert_eq!(label, "type parameter Elem extends Wrap");
        assert_eq!(detail, "Declared by `implements for Elem[]`.");
    }

    #[test]
    fn associated_type_declaration_hovers_with_its_interface() {
        let test = CursorTest::new(
            r#"interface HasItem {
    type It<[CURSOR]em extends HasItem
    function take_item(self) -> string throws never
}"#,
        );
        let (declaration, owner, _) = symbol_parts(info_at(&test));
        assert_eq!(declaration, "type Item extends HasItem");
        assert_eq!(owner.as_deref(), Some("HasItem"));
    }

    #[test]
    fn impl_associated_type_binding_addresses_the_interface_declaration() {
        let test = CursorTest::new(
            r#"interface Yielding {
    type Output
    function yielded(self) -> string throws never
}

class Widget {
    label string
}

implements Yielding for Widget {
    type Out<[CURSOR]put = string;
    function yielded(self) -> string throws never {
        self.label
    }
}"#,
        );
        let (declaration, owner, _) = symbol_parts(info_at(&test));
        assert_eq!(declaration, "type Output");
        assert_eq!(owner.as_deref(), Some("Yielding"));
    }

    #[test]
    fn arithmetic_operator_hovers_the_receiver_impl_method() {
        let test = CursorTest::new(
            r#"function example() -> int {
    1 <[CURSOR]+ 2
}"#,
        );
        let (declaration, owner, _) = symbol_parts(info_at(&test));
        assert!(
            declaration.starts_with("function add(self"),
            "the Add impl method, got: {declaration}"
        );
        assert_eq!(owner.as_deref(), Some("int"));
    }

    #[test]
    fn ordering_operator_hovers_the_compare_declaration() {
        // Primitive comparability is compiler-derived — no source impl
        // exists to navigate to — so the honest target is the interface's
        // own method declaration.
        let test = CursorTest::new(
            r#"function example(a: int, b: int) -> bool {
    a <[CURSOR]< b
}"#,
        );
        let (declaration, owner, _) = symbol_parts(info_at(&test));
        assert!(
            declaration.starts_with("function lt(self"),
            "ordered comparison dispatches Compare.lt, got: {declaration}"
        );
        assert_eq!(owner.as_deref(), Some("baml.ops.Compare"));
    }

    #[test]
    fn inclusive_ordering_operator_hovers_its_own_defaulted_method() {
        let test = CursorTest::new(
            r#"function example(a: int, b: int) -> bool {
    a <[CURSOR]<= b
}"#,
        );
        let (declaration, owner, _) = symbol_parts(info_at(&test));
        assert!(
            declaration.starts_with("function le(self"),
            "`<=` names `Compare.le`, got: {declaration}"
        );
        assert_eq!(owner.as_deref(), Some("baml.ops.Compare"));
    }

    /// `>=` is a `>` token and an `=` token joined by adjacency: a cursor on
    /// the `=` is on the operator.
    #[test]
    fn cursor_on_the_tail_of_a_joined_operator_hovers_the_operator() {
        let test = CursorTest::new(
            r#"function example(a: int, b: int) -> bool {
    a ><[CURSOR]= b
}"#,
        );
        let (declaration, owner, _) = symbol_parts(info_at(&test));
        assert!(
            declaration.starts_with("function ge(self"),
            "`>=` names `Compare.ge`, got: {declaration}"
        );
        assert_eq!(owner.as_deref(), Some("baml.ops.Compare"));
    }

    /// The end of a file without a trailing newline belongs to its last
    /// token: a cursor there hovers that token.
    #[test]
    fn cursor_at_the_end_of_the_file_hovers_the_last_token() {
        let test = CursorTest::new(
            r#"enum Status {
    Active
}

let current = Status.Active<[CURSOR]"#,
        );
        let (declaration, owner, _) = symbol_parts(info_at(&test));
        assert!(
            declaration.starts_with("Active"),
            "the variant under the cursor, got: {declaration}"
        );
        assert_eq!(owner.as_deref(), Some("Status"));
    }

    #[test]
    fn index_operator_hovers_the_container_impl() {
        let test = CursorTest::new(
            r#"function example(xs: int[]) -> int? {
    xs<[CURSOR][0]
}"#,
        );
        let (declaration, owner, _) = symbol_parts(info_at(&test));
        assert!(
            declaration.starts_with("function index(self"),
            "indexing dispatches Index.index, got: {declaration}"
        );
        assert_eq!(owner.as_deref(), Some("T[]"));
    }

    #[test]
    fn tuple_slot_hovers_its_type() {
        let test = CursorTest::new("function example(t: (int, string)) -> string { t.<[CURSOR]1 }");
        let (declaration, owner, docstring) = symbol_parts(info_at(&test));
        assert_eq!(declaration, "t.1: string");
        assert_eq!(owner, None);
        assert_eq!(docstring, None);
    }

    #[test]
    fn tuple_slot_dot_hovers_its_type() {
        for (source, expected) in [
            (
                "function f(t: (int, string)) -> string { t<[CURSOR].1 }",
                "t.1: string",
            ),
            (
                "function f(t: (int, string)?) -> string? { t<[CURSOR]?.1 }",
                "t?.1: string | null",
            ),
            (
                "function f(t: ((int, string), bool)) -> string { t.0<[CURSOR].1 }",
                "t.0.1: string",
            ),
            (
                "function f(t: ((int, string), bool)) -> string { t<[CURSOR].0.1 }",
                "t.0: (int, string)",
            ),
        ] {
            let test = CursorTest::new(source);
            let (declaration, ..) = symbol_parts(info_at(&test));
            assert_eq!(declaration, expected);
        }
    }

    #[test]
    fn chained_tuple_slots_have_independent_hover_types() {
        let test = CursorTest::new(
            "function example(t: ((int, string), bool)) -> string { t.0.<[CURSOR]1 }",
        );
        let (declaration, ..) = symbol_parts(info_at(&test));
        assert_eq!(declaration, "t.0.1: string");
        let test = CursorTest::new(
            "function example(t: ((int, string), bool)) -> string { t.<[CURSOR]0.1 }",
        );
        let (declaration, ..) = symbol_parts(info_at(&test));
        assert_eq!(declaration, "t.0: (int, string)");
    }

    #[test]
    fn optional_tuple_slot_hovers_include_null() {
        for (source, expected) in [
            (
                "function f(t: (int, string)) -> string { t?.<[CURSOR]1 }",
                "t?.1: string",
            ),
            (
                "function f(t: (int, string)?) -> string? { t?.<[CURSOR]1 }",
                "t?.1: string | null",
            ),
            (
                "function f(t: ((int, string), bool)?) -> string? { t?.0.<[CURSOR]1 }",
                "t?.0.1: string | null",
            ),
            (
                "function f(t: ((int, string), bool)?) -> string? { t?.<[CURSOR]0.1 }",
                "t?.0: (int, string) | null",
            ),
        ] {
            let test = CursorTest::new(source);
            let (declaration, ..) = symbol_parts(info_at(&test));
            assert_eq!(declaration, expected);
        }
    }

    #[test]
    fn tuple_slot_has_no_declaration_target() {
        let test = CursorTest::new("function example(t: (int, string)) -> string { t.<[CURSOR]1 }");
        assert!(
            crate::resolve::symbol_at(&test.db, test.cursor.file, test.cursor.offset).is_none()
        );
    }

    #[test]
    fn operator_on_user_impl_hovers_the_user_method() {
        let test = CursorTest::new(
            r#"class Meters {
    value int
}

implements baml.ops.Add<Meters> for Meters {
    type Output = Meters;
    function add(self, rhs: Meters) -> Meters throws never {
        Meters { value: self.value + rhs.value }
    }
}

function example(a: Meters, b: Meters) -> Meters {
    a <[CURSOR]+ b
}"#,
        );
        let (declaration, owner, _) = symbol_parts(info_at(&test));
        assert!(
            declaration.starts_with("function add(self, rhs: Meters)"),
            "the user impl's override, got: {declaration}"
        );
        assert_eq!(owner.as_deref(), Some("Meters"));
    }

    #[test]
    fn operator_on_unpinned_receiver_falls_back_to_the_interface_method() {
        let test = CursorTest::new(
            r#"function combine<T extends baml.ops.Add<T, Output = T>>(a: T, b: T) -> T {
    a <[CURSOR]+ b
}"#,
        );
        let (declaration, owner, _) = symbol_parts(info_at(&test));
        assert!(
            declaration.starts_with("function add(self"),
            "the interface declaration, got: {declaration}"
        );
        assert_eq!(owner.as_deref(), Some("baml.ops.Add"));
    }

    #[test]
    fn method_declaration_name_hovers_like_its_call_sites() {
        let test = CursorTest::new(
            r#"class Widget {
    label string

    function describe<[CURSOR]_self(self) -> string {
        self.label
    }
}"#,
        );
        let (declaration, owner, _) = symbol_parts(info_at(&test));
        assert!(
            declaration.starts_with("function describe_self(self)"),
            "got: {declaration}"
        );
        assert_eq!(owner.as_deref(), Some("Widget"));
    }

    #[test]
    fn interface_hover_renders_members_in_priority_order() {
        let test = CursorTest::new(
            r#"interface Sto<[CURSOR]re {
    type Item extends Store
    capacity: int
    function get(self, key: string) -> string throws never
    function get_or(self, key: string, fallback: string) -> string throws never {
        fallback
    }
}"#,
        );
        let info = info_at(&test);
        let block = info.to_hover_block();
        // The `{ ... }` suffix marks `get_or` as defaulted (an implementor
        // may omit it), distinguishing it from the bare required signature.
        let expected = "interface Store {\n    type Item extends Store;\n    capacity: int,\n    function get(self, key: string) -> string throws never\n    function get_or(self, key: string, fallback: string) -> string throws never { ... }\n}";
        assert_eq!(block, expected);
        assert_eq!(info.owner_path(), Some("root"));
    }

    #[test]
    fn interface_hover_caps_the_member_list() {
        let test = CursorTest::new(
            r#"interface Wi<[CURSOR]de {
    a: int
    b: int
    c: int
    d: int
    e: int
    f: int
    g: int
    h: int
    i: int
    j: int
}"#,
        );
        let info = info_at(&test);
        let hover = info.to_hover_block();
        assert!(
            hover.contains("// … +2 more"),
            "ten members cap at eight, got:\n{hover}"
        );
        assert!(!hover.contains("i: int"), "capped tail elided:\n{hover}");
        // The describe surface stays complete.
        assert!(info.to_describe_block().contains("j: int"));
    }

    #[test]
    fn impl_method_hover_shows_the_inferred_narrow_throws() {
        // The interface declares `throws string`; the impl's body throws
        // nothing. Concrete calls get the narrow contract, so hover shows
        // the impl's own inferred `throws never`, not `_` and not the
        // interface's declared top.
        let test = CursorTest::new(
            r#"interface Fallible {
    function act(self) -> string throws string
}

class Safe {
    label string
    implements Fallible {
        function a<[CURSOR]ct(self) -> string {
            self.label
        }
    }
}"#,
        );
        let (declaration, owner, _) = symbol_parts(info_at(&test));
        assert_eq!(declaration, "function act(self) -> string throws never");
        assert_eq!(owner.as_deref(), Some("Safe"));
    }

    #[test]
    fn template_literal_text_hovers_the_tag_driver() {
        // Prose inside a tagged template addresses the DRIVER function —
        // not `string.from`/companion machinery whose desugared spans alias
        // the text, and not same-spelled locals.
        let test = CursorTest::new(
            r#"//baml:tagged_string
/// Builds a shouted string from the template parts.
function shout(body: () -> baml.TaggedString) -> string throws never {
    "loud"
}

function example(name: string) -> string {
    shout`hello na<[CURSOR]me and welcome`
}"#,
        );
        let info = info_at(&test);
        let TypeInfo::Function {
            name, docstring, ..
        } = &info
        else {
            panic!("template text hovers the driver, got: {info:?}");
        };
        assert_eq!(name, "shout");
        assert!(docstring.as_deref().is_some_and(|d| d.contains("shouted")));
    }

    #[test]
    fn default_template_text_documents_the_template_form() {
        // Untagged template prose — including words that spell keywords —
        // documents the template literal, never a keyword or a local.
        let test = CursorTest::new(
            r#"function example(name: string) -> string {
    `thanks f<[CURSOR]or visiting ${name}`
}"#,
        );
        let TypeInfo::Documentation { label, .. } = info_at(&test) else {
            panic!("default template text documents the form");
        };
        assert_eq!(label, "template string");
    }

    #[test]
    fn template_interpolations_resolve_as_ordinary_code() {
        // Inside `${…}` the normal rules apply: the parameter hovers as a
        // parameter even though the desugared `string.from` concat wraps it.
        let test = CursorTest::new(
            r#"function example(name: string) -> string {
    `hello ${na<[CURSOR]me}!`
}"#,
        );
        let info = info_at(&test);
        let TypeInfo::LocalVar { name, ty, .. } = &info else {
            panic!("interpolation resolves the parameter, got: {info:?}");
        };
        assert_eq!(name, "name");
        assert_eq!(ty, "string");
    }

    #[test]
    fn llm_prompt_text_hovers_the_prompt_driver() {
        // The screenshot case: prose inside an llm function's prompt used
        // to hover `baml.sap.parse` (a companion whose desugared spans
        // alias the prompt). It addresses the prompt DRIVER now.
        let test = CursorTest::new(
            r#"function chat(message: string) -> string {
    client "openai/gpt-4o-mini"
    prompt `Respond help<[CURSOR]fully to ${message}.`
}"#,
        );
        let info = info_at(&test);
        let TypeInfo::Function { name, .. } = &info else {
            panic!("prompt text hovers the prompt driver, got: {info:?}");
        };
        assert_eq!(name, "prompt");
    }

    #[test]
    fn llm_prompt_hover_survives_companion_span_aliasing() {
        // The demo-project crash: llm companions are synthesized items whose
        // spans alias the prompt text; resolving through a pre-expansion body
        // query panicked "no entry found for key". All body reads go through
        // HIR's canonical accessors now.
        let test = CursorTest::new(
            r#"client Terra = openai.ResponsesClient.new(model = "gpt-5.6-terra");

function helpful_turn(username: string, history: string[]) -> string {
    client: Terra
    prompt: `
        Respond to discord user ${username}'s mes<[CURSOR]sage helpfully.

        # History
        ${for (let h in history)}
            ${h}
        ${endfor}

        ${ctx.output_format()}
    `
}"#,
        );
        let info = info_at(&test);
        let TypeInfo::Function { name, .. } = &info else {
            panic!("prompt prose hovers the driver, got: {info:?}");
        };
        assert_eq!(name, "prompt");
    }

    #[test]
    fn llm_prompt_interpolation_resolves_the_parameter() {
        let test = CursorTest::new(
            r#"client Terra = openai.ResponsesClient.new(model = "gpt-5.6-terra");

function helpful_turn(username: string, history: string[]) -> string {
    client: Terra
    prompt: `
        Respond to ${user<[CURSOR]name} helpfully.
        ${ctx.output_format()}
    `
}"#,
        );
        let info = info_at(&test);
        let TypeInfo::LocalVar { name, ty, .. } = &info else {
            panic!("interpolation resolves the parameter, got: {info:?}");
        };
        assert_eq!(name, "username");
        assert_eq!(ty, "string");
    }

    #[test]
    fn prompt_ctx_hovers_the_driver_frame_param() {
        // `ctx` has no binding at the use site — inference injects it from
        // `ai.prompt`'s `body` callback signature, and hover reads the same
        // slot.
        let test = CursorTest::new(
            r#"client Terra = openai.ResponsesClient.new(model = "gpt-5.6-terra");

function helpful_turn(username: string) -> string {
    client: Terra
    prompt: `
        Respond to ${username}.
        ${ct<[CURSOR]x.output_format}
    `
}"#,
        );
        let info = info_at(&test);
        let TypeInfo::LocalVar { name, ty, .. } = &info else {
            panic!("ctx hovers as the frame param, got: {info:?}");
        };
        assert_eq!(name, "ctx");
        assert_eq!(ty, "ai.Context");
    }

    #[test]
    fn item_owners_are_the_package_as_the_reader_addresses_it() {
        // Class/enum owners come from `file_package`, never from string
        // surgery on the canonical fqn (which spelled `root`).
        let class = CursorTest::new(
            r#"class Poi<[CURSOR]nt {
    x int
}"#,
        );
        assert_eq!(info_at(&class).owner_path(), Some("root"));

        let en = CursorTest::new(
            r#"enum Sta<[CURSOR]tus {
    Active
}"#,
        );
        assert_eq!(info_at(&en).owner_path(), Some("root"));
    }
}
