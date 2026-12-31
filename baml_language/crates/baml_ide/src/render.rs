use baml_base::{LangRoots, Name, SourceFile, SourceRoot};
use baml_compiler2_hir::{
    item_data::{FunctionData, GenericParamData},
    package::lang_roots,
    type_ref::{TypeRefId, TypeRefStore},
};
use baml_compiler2_hir_ty::render::Viewpoint;
use baml_type::{DeclName, Ty, TyRenderStrategy, TypeName, user_facing::humanize_type_string};

/// A package's display label for listings, exports, and generated SDKs, as
/// seen from `viewer` — the package the reader is in: the package whose
/// program a listing or a generated SDK describes, the package being
/// exported, the file a hover is answered for
/// ([`Viewpoint::display_package`]: its declared name, else the name
/// `viewer`'s nearest edge reaches it by, else the stand-in). A database may
/// hold many packages, so no output is rendered from a package the reader
/// is not in. Display only: the SDK boundary keys its symbols on it until it
/// refers to declarations by image identity.
pub fn package_label(
    db: &dyn baml_compiler2_hir::Db,
    viewer: SourceRoot,
    root: SourceRoot,
) -> Name {
    Viewpoint::user_facing(db, viewer).display_label(root)
}

/// The name `viewer`'s root namespace addresses `root` by, for a listing a
/// reader pastes back into `baml describe`: the viewer's edge name for it
/// where it has one — a dependency declared `foo` but depended on as `bar`
/// resolves only as `bar` — else its display label ([`package_label`]), which
/// is also the viewer's own.
pub fn package_address(
    db: &dyn baml_compiler2_hir::Db,
    viewer: SourceRoot,
    root: SourceRoot,
) -> Name {
    let viewpoint = Viewpoint::user_facing(db, viewer);
    match viewpoint.package_prefix(root) {
        Some(prefix) => Name::new(prefix.as_ref()),
        None => viewpoint.display_label(root),
    }
}

pub fn labelled_head(
    db: &dyn baml_compiler2_hir::Db,
    viewer: SourceRoot,
    decl: &DeclName,
) -> TypeName {
    Viewpoint::user_facing(db, viewer).labelled_head(decl)
}

/// Who is reading an IDE answer, and the one viewpoint every path in that
/// answer is spelled from: a file (hover — paths as source in that file
/// writes them, bare for its own namespace) or a package as a whole
/// (`baml describe` — the package's root namespace, where every item of the
/// package is `root.<ns>.<Name>` or bare). Hover and describe share the code
/// that assembles an answer; the reader is what they do not share.
pub struct Reader<'a> {
    db: &'a dyn baml_compiler2_hir::Db,
    viewpoint: Viewpoint<'a>,
    viewer: SourceRoot,
}

impl<'a> Reader<'a> {
    pub fn of_file(db: &'a dyn baml_compiler2_hir::Db, file: SourceFile) -> Self {
        Self {
            db,
            viewpoint: Viewpoint::for_file(db, file),
            viewer: file.source_root(db),
        }
    }

    pub fn of_package(db: &'a dyn baml_compiler2_hir::Db, viewer: SourceRoot) -> Self {
        Self {
            db,
            viewpoint: Viewpoint::user_facing(db, viewer),
            viewer,
        }
    }

    pub fn viewer(&self) -> SourceRoot {
        self.viewer
    }

    pub fn display_ty(&self, ty: &Ty) -> String {
        ty.render_with(&IdeTyRender {
            viewpoint: &self.viewpoint,
            collapse_aliases: None,
        })
    }

    pub fn display_addressable_ty(&self, ty: &Ty) -> String {
        ty.render_with(&IdeTyRender {
            viewpoint: &self.viewpoint,
            collapse_aliases: Some(lang_roots(self.db)),
        })
    }

    pub fn addressable_path(&self, qtn: &DeclName) -> String {
        IdeTyRender {
            viewpoint: &self.viewpoint,
            collapse_aliases: Some(lang_roots(self.db)),
        }
        .path(qtn)
    }
}

/// The IDE's naming policy over a [`Viewpoint`]: the viewpoint spells every
/// declaration — bare in the viewing namespace, `root.`-qualified elsewhere
/// in the viewer's package, the viewer's edge name for a dependency, every
/// package spelled when canonical — and this adds the two IDE-only choices:
/// whether a builtin companion class collapses to its lowercase alias
/// (`baml.String` → `string`, `baml.media.Image` → `image`, `baml.json.json`
/// → `json`), which describe, hover and signatures opt into, and `callback`
/// for a synthetic effect parameter in every mode. Implements
/// [`TyRenderStrategy`] so the structural walk lives once in `baml_type`.
struct IdeTyRender<'v, 'a> {
    viewpoint: &'v Viewpoint<'a>,
    collapse_aliases: Option<LangRoots>,
}

impl IdeTyRender<'_, '_> {
    fn path(&self, qtn: &DeclName) -> String {
        if let Some(lang) = self.collapse_aliases
            && let Some(alias) = qtn.builtin_alias(lang)
        {
            return alias.to_string();
        }
        self.viewpoint.path(qtn)
    }
}

impl TyRenderStrategy<DeclName> for IdeTyRender<'_, '_> {
    fn qtn(&self, qtn: &DeclName) -> String {
        self.path(qtn)
    }

    fn type_var(&self, name: &Name) -> String {
        if baml_type::is_synthetic_effect_param(name) {
            "callback".to_string()
        } else {
            name.to_string()
        }
    }
}

/// The addressable spelling of a declaration as `viewer`'s root namespace
/// writes it: the shortest form that pastes back into `baml describe`, which
/// resolves from there — a builtin companion's lowercase alias (`string`);
/// the viewer's own type by its bare name at package root, `root.<ns>.<Name>`
/// in a namespace (the viewer's package is addressed as `root`); any other
/// package's type by the path the viewer reaches it under
/// (`baml.json.JsonObject`). Source in another namespace of the package
/// writes the first form `root.`-qualified ([`addressable_path_for_file`]).
pub fn addressable_path(
    db: &dyn baml_compiler2_hir::Db,
    viewer: SourceRoot,
    qtn: &DeclName,
) -> String {
    Reader::of_package(db, viewer).addressable_path(qtn)
}

pub fn addressable_path_for_file(
    db: &dyn baml_compiler2_hir::Db,
    file: SourceFile,
    qtn: &DeclName,
) -> String {
    IdeTyRender {
        viewpoint: &Viewpoint::for_file(db, file),
        collapse_aliases: Some(lang_roots(db)),
    }
    .path(qtn)
}

pub fn display_ty_for_file(db: &dyn baml_compiler2_hir::Db, file: SourceFile, ty: &Ty) -> String {
    ty.render_with(&IdeTyRender {
        viewpoint: &Viewpoint::for_file(db, file),
        collapse_aliases: None,
    })
}

/// Render `ty` as a reader anywhere in `viewer`'s package writes it: the
/// package's own declarations bare at its root namespace and `root.ns.Name`
/// elsewhere, every other package by the viewer's edge name. The hover and
/// describe form for a declaration READ from `viewer` but defined elsewhere
/// (another package, another namespace), whose own file is not the reader's.
pub fn display_ty_for_viewer(
    db: &dyn baml_compiler2_hir::Db,
    viewer: SourceRoot,
    ty: &Ty,
) -> String {
    Reader::of_package(db, viewer).display_ty(ty)
}

/// Like [`display_ty_for_file`], but collapses builtin companion classes to
/// their lowercase primitive/keyword alias (`baml.String` → `string`,
/// `baml.media.Image` → `image`, `baml.json.json` → `json`). This is the
/// canonical type printer used by the describe + hover + signature paths;
/// other call sites (diagnostics, completions, inlay hints) keep the
/// un-collapsed [`display_ty_for_file`].
pub fn display_ty_canonical_for_file(
    db: &dyn baml_compiler2_hir::Db,
    file: SourceFile,
    ty: &Ty,
) -> String {
    ty.render_with(&IdeTyRender {
        viewpoint: &Viewpoint::for_file(db, file),
        collapse_aliases: Some(lang_roots(db)),
    })
}

pub fn display_addressable_ty(
    db: &dyn baml_compiler2_hir::Db,
    viewer: SourceRoot,
    ty: &Ty,
) -> String {
    Reader::of_package(db, viewer).display_addressable_ty(ty)
}

fn type_ref_needs_postfix_parens(store: &TypeRefStore, id: TypeRefId) -> bool {
    use baml_compiler2_hir::type_ref::TypeRefKind;
    matches!(
        store[id].kind,
        TypeRefKind::Union { .. } | TypeRefKind::Function { .. }
    )
}

fn display_type_ref_as_postfix_base(store: &TypeRefStore, id: TypeRefId) -> String {
    let rendered = display_type_ref(store, id);
    if type_ref_needs_postfix_parens(store, id) {
        format!("({rendered})")
    } else {
        rendered
    }
}

fn display_type_ref_as_function_result(store: &TypeRefStore, id: TypeRefId) -> String {
    use baml_compiler2_hir::type_ref::TypeRefKind;
    let rendered = display_type_ref(store, id);
    if matches!(store[id].kind, TypeRefKind::Function { .. }) {
        format!("({rendered})")
    } else {
        rendered
    }
}

/// Format a firewall type reference as a brief source-level type string
/// (last path segment only, generics dropped). For callers holding firewall
/// item data (`FunctionData::type_refs`, `InterfaceData::type_refs`, …).
///
/// NOTE: this is deliberately NOT
/// [`TypeRefStore::display`], which is the *full* `Display` form (whole path
/// + generic args); hover signatures use that form via [`TypeForm::Full`].
pub fn display_type_ref(store: &TypeRefStore, id: TypeRefId) -> String {
    use baml_compiler2_hir::type_ref::TypeRefKind as K;
    let rendered = match &store[id].kind {
        K::Path { path, .. } => path
            .last()
            .map(|n| n.as_str().to_string())
            .unwrap_or_else(|| "unknown".to_string()),
        K::AssociatedTypeProjection { .. } => store.display(id).to_string(),
        K::Int => "int".to_string(),
        K::Bigint => "bigint".to_string(),
        K::Float => "float".to_string(),
        K::String => "string".to_string(),
        K::Bool => "bool".to_string(),
        K::Null => "null".to_string(),
        K::Uint8Array => "uint8array".to_string(),
        K::Optional { inner } => format!("{}?", display_type_ref_as_postfix_base(store, *inner)),
        K::List { inner } => format!("{}[]", display_type_ref_as_postfix_base(store, *inner)),
        K::Map { key, value } => format!(
            "map<{}, {}>",
            display_type_ref(store, *key),
            display_type_ref(store, *value)
        ),
        K::Union { variants } => variants
            .iter()
            .map(|&v| display_type_ref(store, v))
            .collect::<Vec<_>>()
            .join(" | "),
        K::Tuple { elements } => {
            let parts: Vec<String> = elements
                .iter()
                .map(|&e| display_type_ref(store, e))
                .collect();
            baml_type::render_tuple(&parts)
        }
        K::Literal { value } => value.to_string(),
        K::Function {
            call,
            params,
            ret,
            lends,
            throws,
        } => {
            let ps: Vec<String> = params
                .iter()
                .map(|p| {
                    let (hold, ty) = (p.hold, display_type_ref(store, p.ty));
                    match &p.name {
                        Some(name) => {
                            let optional = if p.optional { "?" } else { "" };
                            format!("{hold}{name}{optional}: {ty}")
                        }
                        None => hold.unnamed(&ty, matches!(store[p.ty].kind, K::Function { .. })),
                    }
                })
                .collect();
            let throws = throws
                .map(|t| display_type_ref(store, t))
                .map(|throws| format!(" throws {throws}"))
                .unwrap_or_default();
            let lends = lends
                .as_ref()
                .map_or_else(String::new, |lends| format!(" {lends}"));
            format!(
                "{call}({}) -> {}{lends}{throws}",
                ps.join(", "),
                display_type_ref_as_function_result(store, *ret),
            )
        }
        K::Unknown => "unknown".to_string(),
        K::Never => "never".to_string(),
        K::Type => "type".to_string(),
        K::Infer => "_".to_string(),
        K::Error | K::Missing => "unknown".to_string(),
    };
    humanize_type_string(&rendered)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TypeForm {
    Brief,
    #[default]
    Full,
}

impl TypeForm {
    fn render(self, store: &TypeRefStore, id: TypeRefId) -> String {
        match self {
            TypeForm::Brief => display_type_ref(store, id),
            TypeForm::Full => store.display(id).to_string(),
        }
    }
}

pub const MISSING_RETURN: &str = "!error";

pub const PENDING_INFERENCE: &str = "_";

/// One type slot of a signature, kept *typed* until [`FnSigParts::render`]:
/// strings exist only at the final render, so naming policy and form live in
/// one place and machine consumers can reach the types themselves.
#[derive(Clone)]
pub enum SigSlot<'db> {
    Resolved(&'db Ty),
    /// The declaration's own syntax (firewall type reference), for slots
    /// with no resolved type at hand — and the only form that preserves the
    /// user's spelling of expanded aliases.
    Syntax(&'db TypeRefStore, TypeRefId),
    /// A *mandatory* annotation that is absent (mid-edit declarations):
    /// renders [`MISSING_RETURN`]. BAML requires declarations to write
    /// return types (and interface method signatures their `throws`), so
    /// this is an error state to display, never an implicit type.
    Missing,
    /// A contract the language legitimately infers (an omitted `throws`; a
    /// lambda return) that this caller's data cannot see: renders
    /// [`PENDING_INFERENCE`]. Never invent a contract the compiler did not
    /// check.
    Inferred,
    ResolvedOwned(Ty),
}

impl SigSlot<'_> {
    fn render(&self, db: &dyn baml_compiler2_hir::Db, file: SourceFile, style: SigStyle) -> String {
        match self {
            SigSlot::Resolved(ty) => {
                if style.canonical_resolved {
                    display_ty_canonical_for_file(db, file, ty)
                } else {
                    display_ty_for_file(db, file, ty)
                }
            }
            SigSlot::ResolvedOwned(ty) => {
                if style.canonical_resolved {
                    display_ty_canonical_for_file(db, file, ty)
                } else {
                    display_ty_for_file(db, file, ty)
                }
            }
            SigSlot::Syntax(store, id) => style.type_form.render(store, *id),
            SigSlot::Missing => MISSING_RETURN.to_string(),
            SigSlot::Inferred => PENDING_INFERENCE.to_string(),
        }
    }
}

pub struct SigParam<'db> {
    pub name: String,
    pub optional: bool,
    /// `None` renders the bare name — the `self` receiver, as written.
    pub ty: Option<SigSlot<'db>>,
}

pub struct FnSigParts<'db> {
    pub is_inline: bool,
    pub name: String,
    pub generics: Vec<String>,
    pub params: Vec<SigParam<'db>>,
    pub ret: SigSlot<'db>,
    /// Always rendered — an explicit ` throws never` when that is the
    /// resolved contract; [`SigSlot::Inferred`] when the source omitted the
    /// clause and only unresolved data is at hand.
    pub throws: SigSlot<'db>,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct SigStyle {
    pub keyword_and_name: bool,
    pub hide_self_receiver: bool,
    pub type_form: TypeForm,
    pub canonical_resolved: bool,
}

impl<'db> FnSigParts<'db> {
    pub fn of_function_data(data: &'db FunctionData) -> FnSigParts<'db> {
        FnSigParts {
            is_inline: data.is_inline,
            name: data.name.as_str().to_string(),
            generics: render_generic_params(&data.generic_params, &data.type_refs),
            params: data
                .params
                .iter()
                .map(|param| SigParam {
                    name: param.name.as_str().to_string(),
                    optional: param.has_default,
                    ty: param
                        .type_ref
                        .map(|id| SigSlot::Syntax(&data.type_refs, id)),
                })
                .collect(),
            ret: data
                .return_type
                .map(|id| SigSlot::Syntax(&data.type_refs, id))
                .unwrap_or(SigSlot::Missing),
            throws: data
                .throws
                .map(|id| SigSlot::Syntax(&data.type_refs, id))
                .unwrap_or(SigSlot::Inferred),
        }
    }

    /// Signature parts for a method known only by its exported descriptor —
    /// a mounted or precompiled impl's method, which has no source item in
    /// this database. Every slot is resolved; a `self` receiver stays bare;
    /// synthetic callback effect parameters are elided like every other
    /// renderer does.
    pub fn of_exported(
        exported: &'db baml_compiler2_hir_ty::package_interface::ExportedFunction,
    ) -> FnSigParts<'db> {
        FnSigParts {
            is_inline: exported.inline.is_some(),
            name: exported.name.as_str().to_string(),
            generics: exported
                .generic_params
                .iter()
                .filter(|param| !baml_type::is_synthetic_effect_param(param.name()))
                .map(|param| param.name().to_string())
                .collect(),
            params: exported
                .params
                .iter()
                .map(|param| {
                    let name = param
                        .name
                        .as_ref()
                        .map_or_else(|| "_".to_string(), |name| name.as_str().to_string());
                    SigParam {
                        ty: (name != "self").then_some(SigSlot::Resolved(&param.ty)),
                        optional: param.is_optional(),
                        name,
                    }
                })
                .collect(),
            ret: SigSlot::Resolved(&exported.return_type),
            throws: SigSlot::Resolved(&exported.callable_throws),
        }
    }

    pub fn render(
        &self,
        db: &dyn baml_compiler2_hir::Db,
        file: SourceFile,
        style: SigStyle,
    ) -> String {
        self.render_with(style, |slot| slot.render(db, file, style))
    }

    pub fn render_for_viewer(
        &self,
        db: &dyn baml_compiler2_hir::Db,
        viewer: SourceRoot,
        style: SigStyle,
    ) -> String {
        self.render_for(&Reader::of_package(db, viewer), style)
    }

    pub fn render_for(&self, reader: &Reader<'_>, style: SigStyle) -> String {
        let display = |ty: &Ty| {
            if style.canonical_resolved {
                reader.display_addressable_ty(ty)
            } else {
                reader.display_ty(ty)
            }
        };
        self.render_with(style, |slot| match slot {
            SigSlot::Resolved(ty) => display(ty),
            SigSlot::ResolvedOwned(ty) => display(ty),
            SigSlot::Syntax(store, id) => style.type_form.render(store, *id),
            SigSlot::Missing => MISSING_RETURN.to_string(),
            SigSlot::Inferred => PENDING_INFERENCE.to_string(),
        })
    }

    fn render_with(
        &self,
        style: SigStyle,
        render_slot: impl Fn(&SigSlot<'db>) -> String,
    ) -> String {
        let params = self
            .params
            .iter()
            .enumerate()
            .filter_map(|(idx, param)| {
                if style.hide_self_receiver && idx == 0 && param.name == "self" {
                    return None;
                }
                Some(match &param.ty {
                    Some(slot) => {
                        let optional = if param.optional { "?" } else { "" };
                        format!("{}{}: {}", param.name, optional, render_slot(slot))
                    }
                    None => param.name.clone(),
                })
            })
            .collect::<Vec<_>>()
            .join(", ");
        let ret = format!(" -> {}", render_slot(&self.ret));
        let throws = format!(" throws {}", render_slot(&self.throws));
        if style.keyword_and_name {
            let generics = if self.generics.is_empty() {
                String::new()
            } else {
                format!("<{}>", self.generics.join(", "))
            };
            let inline_prefix = if self.is_inline { "inline " } else { "" };
            format!(
                "{inline_prefix}function {}{generics}({params}){ret}{throws}",
                self.name
            )
        } else {
            format!("({params}){ret}{throws}")
        }
    }
}

pub fn render_generic_params(params: &[GenericParamData], store: &TypeRefStore) -> Vec<String> {
    params
        .iter()
        .map(|param| match render_generic_bounds(param, store) {
            Some(bounds) => format!("{} extends {bounds}", param.name.as_str()),
            None => param.name.as_str().to_string(),
        })
        .collect()
}

pub fn render_generic_bounds(param: &GenericParamData, store: &TypeRefStore) -> Option<String> {
    if param.bounds.is_empty() {
        return None;
    }
    Some(
        param
            .bounds
            .iter()
            .map(|&id| store.display(id).to_string())
            .collect::<Vec<_>>()
            .join(" & "),
    )
}
