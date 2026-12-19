use baml_base::{Name, SourceFile};
use baml_compiler2_hir::{
    contributions::DefinitionKind,
    resolve::{
        NamespaceMember, NamespaceMemberKind, ScopeName, ScopeNameKind, TypeScopeName,
        TypeScopeNameKind,
    },
};
use baml_compiler2_hir_ty::method_resolution::{MemberCandidate, MemberDecl, MemberSource};
use text_size::TextRange;

use super::{
    item::{Completion, CompletionInsert, CompletionKind, CompletionRelevance},
    render,
    render::MemberForm,
};

pub(super) struct Completions<'db> {
    db: &'db dyn baml_compiler2_hir::Db,
    file: SourceFile,
    source_range: TextRange,
    internals: crate::symbols::Internals,
    items: Vec<Completion>,
}

impl<'db> Completions<'db> {
    pub(super) fn new(
        db: &'db dyn baml_compiler2_hir::Db,
        file: SourceFile,
        source_range: TextRange,
        typed: &str,
    ) -> Self {
        Self {
            db,
            file,
            source_range,
            internals: crate::symbols::Internals::for_query(typed),
            items: Vec::new(),
        }
    }

    pub(super) fn into_sorted(mut self) -> Vec<Completion> {
        self.items.sort_by(|a, b| {
            b.relevance
                .score()
                .cmp(&a.relevance.score())
                .then_with(|| a.label.cmp(&b.label))
        });
        self.items
    }

    pub(super) fn add_member(&mut self, candidate: &MemberCandidate<'_>, form: MemberForm) {
        use baml_compiler2_hir::loc::DeclRef;

        let (detail, documentation) = render::member(self.db, self.file, &candidate.decl, form);
        let declared_in = match candidate.decl {
            MemberDecl::Method(DeclRef::Source(function)) => Some(function.file(self.db)),
            MemberDecl::ClassField {
                class: DeclRef::Source(class),
                ..
            } => Some(class.file(self.db)),
            MemberDecl::InterfaceField {
                interface: DeclRef::Source(interface),
                ..
            } => Some(interface.file(self.db)),
            MemberDecl::EnumVariant {
                enum_loc: DeclRef::Source(enum_loc),
                ..
            } => Some(enum_loc.file(self.db)),
            MemberDecl::Method(DeclRef::External(_))
            | MemberDecl::ClassField {
                class: DeclRef::External(_),
                ..
            }
            | MemberDecl::InterfaceField {
                interface: DeclRef::External(_),
                ..
            }
            | MemberDecl::EnumVariant {
                enum_loc: DeclRef::External(_),
                ..
            } => None,
        };
        let item = Completion {
            label: candidate.name.as_str().to_string(),
            source_range: self.source_range,
            insert: insert_for_name(&candidate.name, candidate.is_method),
            kind: match (candidate.is_method, &candidate.decl) {
                (true, _) => CompletionKind::Method,
                (false, MemberDecl::EnumVariant { .. }) => CompletionKind::EnumVariant,
                (false, _) => CompletionKind::Field,
            },
            detail,
            documentation,
            relevance: CompletionRelevance {
                is_inherent: matches!(candidate.source, MemberSource::Inherent),
                ..CompletionRelevance::default()
            },
        };
        self.push(declared_in, item);
    }

    pub(super) fn add_namespace_member(&mut self, member: &NamespaceMember<'_>) {
        let (kind, detail, documentation) = match &member.kind {
            NamespaceMemberKind::Item(def) => {
                let (detail, documentation) = render::definition(self.db, self.file, def);
                (definition_kind(def.kind()), detail, documentation)
            }
            NamespaceMemberKind::Namespace => {
                (CompletionKind::Package, Some("namespace".to_string()), None)
            }
        };
        let item = Completion {
            label: member.name.as_str().to_string(),
            source_range: self.source_range,
            insert: insert_for_name(&member.name, kind == CompletionKind::Function),
            kind,
            detail,
            documentation,
            relevance: CompletionRelevance::default(),
        };
        let declared_in = match &member.kind {
            NamespaceMemberKind::Item(def) => Some(def.file(self.db)),
            NamespaceMemberKind::Namespace => None,
        };
        self.push(declared_in, item);
    }

    pub(super) fn add_scope_name(&mut self, entry: &ScopeName<'_>) {
        let (kind, is_local, is_own_package) = match &entry.kind {
            ScopeNameKind::Local { .. } => (CompletionKind::Local, true, false),
            ScopeNameKind::Item(def) => (definition_kind(def.kind()), false, true),
            ScopeNameKind::Package => (CompletionKind::Package, false, false),
        };
        let (detail, documentation) = match &entry.kind {
            ScopeNameKind::Item(def) => render::definition(self.db, self.file, def),
            ScopeNameKind::Local { .. } | ScopeNameKind::Package => (None, None),
        };
        let item = Completion {
            label: entry.name.as_str().to_string(),
            source_range: self.source_range,
            insert: insert_for_name(&entry.name, kind == CompletionKind::Function),
            kind,
            detail,
            documentation,
            relevance: CompletionRelevance {
                is_local,
                is_own_package,
                ..CompletionRelevance::default()
            },
        };
        self.push(None, item);
    }

    pub(super) fn add_type_scope_name(&mut self, entry: &TypeScopeName<'_>) {
        let (kind, is_local, is_own_package) = match &entry.kind {
            TypeScopeNameKind::Item(def) => (definition_kind(def.kind()), false, true),
            TypeScopeNameKind::GenericParam => (CompletionKind::TypeParam, true, false),
            TypeScopeNameKind::Package => (CompletionKind::Package, false, false),
        };
        let (detail, documentation) = match &entry.kind {
            TypeScopeNameKind::Item(def) => render::definition(self.db, self.file, def),
            TypeScopeNameKind::GenericParam | TypeScopeNameKind::Package => (None, None),
        };
        let item = Completion {
            label: entry.name.as_str().to_string(),
            source_range: self.source_range,
            insert: CompletionInsert::Plain(entry.name.as_str().to_string()),
            kind,
            detail,
            documentation,
            relevance: CompletionRelevance {
                is_local,
                is_own_package,
                ..CompletionRelevance::default()
            },
        };
        self.push(None, item);
    }

    pub(super) fn add_builtin_type(&mut self, alias: &str) {
        let item = Completion {
            label: alias.to_string(),
            source_range: self.source_range,
            insert: CompletionInsert::Plain(alias.to_string()),
            kind: CompletionKind::BuiltinType,
            detail: None,
            documentation: baml_builtins2::language_topic(alias).map(|topic| topic.summary.clone()),
            relevance: CompletionRelevance::default(),
        };
        self.push(None, item);
    }

    pub(super) fn add_declaration(&mut self, keyword: &str, snippet: &str) {
        let item = Completion {
            label: keyword.to_string(),
            source_range: self.source_range,
            insert: CompletionInsert::Snippet(snippet.to_string()),
            kind: CompletionKind::Keyword,
            detail: None,
            documentation: baml_builtins2::language_topic(keyword)
                .map(|topic| topic.summary.clone()),
            relevance: CompletionRelevance::default(),
        };
        self.push(None, item);
    }

    pub(super) fn add_attribute(&mut self, name: &str) {
        let item = Completion {
            label: name.to_string(),
            source_range: self.source_range,
            insert: CompletionInsert::Plain(name.to_string()),
            kind: CompletionKind::Attribute,
            detail: None,
            documentation: baml_builtins2::language_topic(name).map(|topic| topic.summary.clone()),
            relevance: CompletionRelevance::default(),
        };
        self.push(None, item);
    }

    pub(super) fn add_keyword(&mut self, keyword: &str) {
        let item = Completion {
            label: keyword.to_string(),
            source_range: self.source_range,
            insert: CompletionInsert::Plain(keyword.to_string()),
            kind: CompletionKind::Keyword,
            detail: None,
            documentation: baml_builtins2::language_topic(keyword)
                .map(|topic| topic.summary.clone()),
            relevance: CompletionRelevance::default(),
        };
        self.push(None, item);
    }

    pub(super) fn add_argument_label(&mut self, name: &Name, ty: &baml_type::Ty) {
        let item = Completion {
            label: name.as_str().to_string(),
            source_range: self.source_range,
            insert: CompletionInsert::Plain(format!("{} = ", name.as_str())),
            kind: CompletionKind::Parameter,
            detail: Some(crate::render::display_ty_canonical_for_file(
                self.db, self.file, ty,
            )),
            documentation: None,
            relevance: CompletionRelevance {
                is_parameter: true,
                ..CompletionRelevance::default()
            },
        };
        self.push(None, item);
    }

    pub(super) fn add_tuple_slot(&mut self, slot: usize, ty: &baml_type::Ty) {
        let item = Completion {
            label: slot.to_string(),
            source_range: self.source_range,
            insert: CompletionInsert::Plain(slot.to_string()),
            kind: CompletionKind::Field,
            detail: Some(crate::render::display_ty_canonical_for_file(
                self.db, self.file, ty,
            )),
            documentation: None,
            relevance: CompletionRelevance {
                is_inherent: true,
                ..CompletionRelevance::default()
            },
        };
        self.push(None, item);
    }

    pub(super) fn add_record_field(
        &mut self,
        class: baml_compiler2_hir::loc::ClassLoc<'_>,
        field: &baml_compiler2_hir::item_data::FieldData,
        ty: Option<&baml_type::Ty>,
    ) {
        let item = Completion {
            label: field.name.as_str().to_string(),
            source_range: self.source_range,
            insert: CompletionInsert::Plain(format!("{}: ", field.name.as_str())),
            kind: CompletionKind::Field,
            detail: ty
                .map(|ty| crate::render::display_ty_canonical_for_file(self.db, self.file, ty)),
            documentation: field.docstring.clone(),
            relevance: CompletionRelevance {
                is_inherent: true,
                ..CompletionRelevance::default()
            },
        };
        self.push(Some(class.file(self.db)), item);
    }

    fn push(&mut self, declared_in: Option<SourceFile>, item: Completion) {
        if self.is_hidden(&item, declared_in) {
            return;
        }
        self.items.push(item);
    }

    fn is_hidden(&self, item: &Completion, declared_in: Option<SourceFile>) -> bool {
        declared_in.is_some_and(|file| self.internals.hides(self.db, &item.label, file))
    }
}

fn insert_for_name(name: &Name, callable: bool) -> CompletionInsert {
    if callable {
        CompletionInsert::Snippet(format!("{}($0)", name.as_str()))
    } else {
        CompletionInsert::Plain(name.as_str().to_string())
    }
}

fn definition_kind(kind: DefinitionKind) -> CompletionKind {
    match kind {
        DefinitionKind::Function => CompletionKind::Function,
        DefinitionKind::Class => CompletionKind::Class,
        DefinitionKind::Enum => CompletionKind::Enum,
        DefinitionKind::Interface => CompletionKind::Interface,
        DefinitionKind::TypeAlias => CompletionKind::TypeAlias,
        DefinitionKind::Let => CompletionKind::Local,
        DefinitionKind::Method => CompletionKind::Method,
        DefinitionKind::Field => CompletionKind::Field,
        DefinitionKind::Variant => CompletionKind::EnumVariant,
        DefinitionKind::Parameter => CompletionKind::Parameter,
        DefinitionKind::Binding => CompletionKind::Local,
        DefinitionKind::AssociatedType => CompletionKind::Other,
    }
}
