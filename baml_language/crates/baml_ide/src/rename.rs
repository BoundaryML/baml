//! `rename` — what F2 rewrites, and what it refuses to.
//!
//! A rename is only as good as the reference search behind it: an edit that
//! misses one occurrence silently breaks the program, which is worse than
//! offering no rename at all. So this module refuses about as much as it
//! renames, and every refusal is a MEASURED gap in [`crate::usages_at`]
//! rather than caution — see [`RenameError::IncompleteReferences`].
//!
//! The edit set is every declaration the language forces to share one
//! spelling, plus every reference to each of them, deduplicated. For most
//! symbols the first list has one entry; for an interface member it has
//! one per `implements` block, because the compiler pairs an impl's members
//! with the interface's BY NAME and rejects a mismatch outright
//! (`MissingInterfaceMethod`, `UnknownInterfaceMember`,
//! `MissingInterfaceField`). See `rename_group` below (crate-private, so
//! named rather than linked).
//!
//! The union and the dedup are both load-bearing: `usages_at` includes an
//! ITEM's declaration but not a member's or a local's, and two group
//! members can report the same span.
//!
//! Every span is checked to spell the name being replaced before any edit
//! is handed back. A span that does not is a bug in the search, and a
//! rename is destructive enough that refusing the whole edit beats writing
//! one wrong byte.
//!
//! The new name is checked by trying it: the edit is applied to a copy of
//! the project, which must have no new error and in which every expression
//! must still name the declaration it did. BAML allows shadowing, so a new
//! name that is already in use can compile and do something else.

use std::{
    panic::{AssertUnwindSafe, resume_unwind},
    sync::mpsc::{self, RecvTimeoutError},
    time::Duration,
};

use baml_base::{Name, SourceFile};
use baml_compiler_diagnostics::{Diagnostic, Severity};
use baml_compiler2_ast::{Expr, PropertySyntax, TemplateTag};
use baml_compiler2_hir::{
    body::{BodyOwnerId, body, body_source_map},
    compiler2_all_files,
    contributions::Definition,
    item_data::{self, MethodOwner},
    loc::{ClassLoc, DeclRef, ImplLoc, InterfaceLoc},
    package::path_package,
    resolve::{TypeScopeNameKind, type_names_in_scope_at},
    scope::FileScopeId,
    semantic_index::{BindingKind, ExprMetadataKey, ExprMetadataScope, PathResolution},
    signature::function_parameter_defaults,
};
use baml_compiler2_hir_ty::{
    extern_loc::{extern_class_row, extern_function_row, extern_interface_row},
    ide::owner_for_scope,
    infer::{MemberResolution, PathBase, infer_body},
    lower::function_signature,
};
use baml_db::{
    ProjectDatabase,
    check::{check_files_parallel, collect_package_level_diagnostics},
};
use baml_syntax::{
    nodes::{AnyId, FileTree, QuoteExpr},
    token::TokenIdx,
    tree::NodeIdOf as _,
};
use salsa::{Cancelled, Database};
use text_size::{TextRange, TextSize};

use crate::{
    resolve::{
        Location, SymbolTarget, member_resolution_target, symbol_at, target_definition,
        variant_target,
    },
    syntax::{dotted_chain_to, find_token_at_offset},
    usages::usages_of,
};

/// Why a rename cannot proceed.
///
/// Every variant reaches the reader as an editor message, so each one says
/// what is wrong rather than that something is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RenameError {
    /// The cursor is not on a name this server can resolve.
    NotASymbol,
    /// The declaration lives outside the workspace. Stdlib and dependency
    /// roots are read-only context, so their names cannot be rewritten.
    NotInWorkspace { name: String },
    /// [`crate::usages_at`] cannot yet find every reference to a symbol of
    /// this kind, so a rename would leave the program broken. The string
    /// names the kind, for a message the reader can act on.
    IncompleteReferences { kind: &'static str },
    /// A class field and an interface field are coupled by SPELLING alone —
    /// the class satisfies the interface with no `field as class_field`
    /// link. Keeping them in step would mean writing that link, which is an
    /// insertion, not a replacement of an existing name.
    ImplicitInterfaceField {
        /// The interface whose field is satisfied by spelling.
        interface: String,
        /// The name both declarations share.
        field: String,
    },
    /// The replacement is not one complete BAML identifier.
    InvalidName { name: String },
    /// The language gives the new name a meaning that wins over an item's.
    Reserved { name: String },
    /// The program does not compile with the edit applied, and it did before.
    WouldNotCompile {
        /// The first new error.
        error: String,
        /// Where it is, as `file:line`.
        at: String,
    },
    /// The new name already means something else at a place the rename would
    /// affect, so a use would silently switch from one declaration to the
    /// other.
    NameCaptured {
        /// The name being replaced.
        name: String,
        new_name: String,
        /// The first affected use, as `file:line`.
        at: String,
    },
    /// A span the search returned does not spell the name being replaced.
    /// Refusing is the only safe answer: the alternative is an edit that
    /// corrupts unrelated source.
    SpanMismatch,
}

impl std::fmt::Display for RenameError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotASymbol => f.write_str("there is no renameable symbol here"),
            Self::NotInWorkspace { name } => write!(
                f,
                "`{name}` is declared outside this project; \
                 standard-library and dependency sources are read-only"
            ),
            Self::IncompleteReferences { kind } => write!(
                f,
                "renaming {kind} is not supported yet: this server cannot yet \
                 find every reference to one, and a partial rename would \
                 leave your code broken"
            ),
            Self::ImplicitInterfaceField { interface, field } => write!(
                f,
                "`{field}` satisfies field `{field}` of interface `{interface}` by \
                 spelling alone; write `{field} as {field}` in the `implements \
                 {interface}` block first, then rename"
            ),
            Self::InvalidName { name } => {
                write!(f, "`{name}` is not a valid BAML identifier")
            }
            Self::Reserved { name } => write!(
                f,
                "`{name}` already has a meaning in BAML; choose another name"
            ),
            Self::WouldNotCompile { error, at } => write!(
                f,
                "this rename would break the program at {at}: {error}; no edit was made"
            ),
            Self::NameCaptured { name, new_name, at } => write!(
                f,
                "`{new_name}` already means something else at {at}; renaming `{name}` \
                 to it would change what the code there refers to"
            ),
            Self::SpanMismatch => f.write_str(
                "internal error: the reference search returned a span that does \
                 not spell the name being renamed; no edit was made",
            ),
        }
    }
}

/// The identifier under the cursor, when it names something renameable.
///
/// This is `textDocument/prepareRename`: the editor uses the range to
/// highlight what is about to change and to pre-fill the input, and treats
/// an error as "F2 does nothing here". Every check [`rename`] makes about
/// the SYMBOL happens here too, so a rename never fails after the reader
/// has typed a new name — only what that name would do can still be
/// rejected.
pub fn prepare_rename(
    db: &dyn baml_compiler2_hir::Db,
    file: SourceFile,
    offset: TextSize,
) -> Result<Location, RenameError> {
    renameable(db, file, offset).map(|target| target.cursor)
}

/// Every span to replace with `new_name`.
///
/// Regular function (not cached); the searches underneath are Salsa-cached.
pub fn rename(
    db: &ProjectDatabase,
    file: SourceFile,
    offset: TextSize,
    new_name: &str,
) -> Result<Vec<Location>, RenameError> {
    let target = renameable(db, file, offset)?;
    if !baml_compiler_diagnostics::runtime_type::is_baml_identifier(new_name) {
        return Err(RenameError::InvalidName {
            name: new_name.to_string(),
        });
    }

    // The declarations were collected and vetted by `renameable`; each
    // group member's references join them here. `usages_at` includes an
    // ITEM's declaration but not a member's or a local's, so the union is
    // what makes the set complete, and the dedup is what keeps a span two
    // members both report from being edited twice.
    let mut spans: Vec<Location> = target.declarations;
    for &symbol in &target.symbols {
        for reference in usages_of(db, file, symbol) {
            if !spans.contains(&reference) {
                spans.push(reference);
            }
        }
    }

    // Fail closed: an edit is only safe if every span it rewrites is
    // currently the name being replaced.
    if !spans
        .iter()
        .all(|span| span_text(db, span) == Some(target.name.as_str()))
    {
        return Err(RenameError::SpanMismatch);
    }
    if target.name != new_name {
        if let [
            SymbolTarget::Item(DeclRef::Source(
                kind @ (Definition::Class(_)
                | Definition::Enum(_)
                | Definition::Interface(_)
                | Definition::TypeAlias(_)),
            )),
        ] = target.symbols[..]
        {
            check_type_name(db, kind, &spans, &target.name, new_name)?;
        }
        if !only_respells(db, &spans, &target.name, new_name) {
            check_result(db, target.symbols[0], &spans, &target.name, new_name)?;
        }
    }
    Ok(spans)
}

// ── the new name ─────────────────────────────────────────────────────────────

/// How many times `text` has the whole word `word`, comments and strings
/// included.
fn count_word(text: &str, word: &str) -> usize {
    text.split(|c: char| !c.is_alphanumeric() && c != '_')
        .filter(|found| *found == word)
        .count()
}

/// Whether the edit only spells one name differently: nothing says `new_name`
/// yet, so it cannot clash or be captured, and nothing says `name` outside
/// `spans`, so no reference was missed. Most renames need no more checking.
fn only_respells(db: &ProjectDatabase, spans: &[Location], name: &str, new_name: &str) -> bool {
    // A package served from its interface has no text to search.
    let mut roots = db.source_roots().into_iter();
    roots.all(|root| root.interface(db).is_none())
        && compiler2_all_files(db).into_iter().all(|file| {
            let edited = spans.iter().filter(|span| span.file == file).count();
            count_word(file.text(db), new_name) == 0 && count_word(file.text(db), name) == edited
        })
}

/// Refuse an edit that adds an error or changes what any code refers to, by
/// applying it to a copy of the project and comparing the two.
fn check_result(
    db: &ProjectDatabase,
    target: SymbolTarget<'_>,
    spans: &[Location],
    name: &str,
    new_name: &str,
) -> Result<(), RenameError> {
    let affected = affected_files(db, target, name, new_name);
    let (edited, edited_files) = db.with_edits(|file| {
        let mut ranges: Vec<_> = spans.iter().filter(|span| span.file == file).collect();
        // Back to front, so earlier offsets stay valid.
        ranges.sort_by_key(|span| std::cmp::Reverse(span.range.start()));
        let mut text = (!ranges.is_empty()).then(|| file.text(db).clone())?;
        for span in ranges {
            text.replace_range(std::ops::Range::<usize>::from(span.range), new_name);
        }
        Some(text)
    });

    let errors = |db: &ProjectDatabase, files: &[SourceFile]| {
        let mut errors = check_files_parallel(db, files).concat();
        errors.extend(collect_package_level_diagnostics(db));
        errors.retain(|diagnostic| diagnostic.severity == Severity::Error);
        errors
    };
    let copies: Vec<_> = affected.iter().map(|file| edited_files[file]).collect();
    let mut edited = Scratch(edited);
    let mut added = on_copy(db, &mut edited.0, |edited| errors(edited, &copies));
    let edited = &edited.0;

    // Meaning first: it says more than the error a changed meaning may cause.
    let mut other_field = None;
    for (&file, &copy) in affected.iter().zip(&copies) {
        db.unwind_if_revision_cancelled();
        let exprs = |db, file| &baml_compiler2_hir::file_semantic_index(db, file).expr_scopes;
        for (before, after) in std::iter::zip(exprs(db, file), exprs(edited, copy)) {
            let old = |only| reading(db, file, *before, only);
            let new = |only| reading(edited, copy, *after, only);
            let spells_new = new(Some(new_name)).is_some();
            if (spells_new || old(Some(name)).is_some())
                && let (Some((was, span)), Some((is, _))) = (old(None), new(None))
            {
                let captured = captured(db, name, new_name, file, span);
                let was: Vec<_> = (was.into_iter())
                    .map(|it| it.map(|(file, token)| (edited_files[&file], token)))
                    .collect();
                if was != is {
                    return Err(captured);
                }
                // `K { a }` became `K { b }`: an error unless `K` has a `b`.
                if is.is_empty() && spells_new && old(Some(new_name)).is_none() {
                    other_field = Some(captured);
                }
            }
        }
    }

    if !added.is_empty() {
        // A program that already has errors may still be renamed in. Messages
        // can quote the renamed name, so match errors by kind and place.
        let place = |error: &Diagnostic| {
            let span = error.primary_span()?;
            Some((span.file_id, usize::from(span.range.start())))
        };
        for known in errors(db, &affected) {
            let known_place = place(&known).and_then(|(id, at)| {
                let mut files = edited_files.iter();
                let (file, copy) = files.find(|(file, _)| file.file_id(db) == id)?;
                let before =
                    |span: &&Location| span.file == *file && usize::from(span.range.end()) <= at;
                let edits = spans.iter().filter(before).count();
                let at = at + edits * new_name.len() - edits * name.len();
                Some((copy.file_id(edited), at))
            });
            added.retain(|error| error.id != known.id || place(error) != known_place);
        }
    }
    let Some(error) = added.first() else {
        return other_field.map_or(Ok(()), Err);
    };
    let at = error.primary_span().and_then(|span| {
        let mut files = edited.workspace_files().into_iter();
        let file = files.find(|file| file.file_id(edited) == span.file_id)?;
        Some(file_and_line(edited, file, span.range.start()))
    });
    Err(RenameError::WouldNotCompile {
        error: error.message.clone(),
        at: at.unwrap_or_default(),
    })
}

/// An edited copy, freed on another thread: that can take half a second, and
/// typing waits until the request is done.
struct Scratch(ProjectDatabase);

impl Drop for Scratch {
    fn drop(&mut self) {
        let copy = std::mem::take(&mut self.0);
        // Without threads (wasm) this frees it here.
        let _ = std::thread::Builder::new().spawn(move || drop(copy));
    }
}

/// `work` on a copy of `live`. Queries on a copy do not notice that the request
/// was cancelled or that an edit is waiting for it, so this thread watches
/// `live` meanwhile and passes that on.
fn on_copy<T: Send>(
    live: &ProjectDatabase,
    copy: &mut ProjectDatabase,
    work: impl FnOnce(&ProjectDatabase) -> T + Send,
) -> T {
    if cfg!(target_arch = "wasm32") {
        return work(copy); // No threads, and nothing to cancel it.
    }
    let worker = copy.clone();
    let (working, done) = mpsc::channel::<()>();
    std::thread::scope(|scope| {
        let result = scope.spawn(move || {
            let _working = working;
            work(&worker)
        });
        while done.recv_timeout(Duration::from_millis(5)) == Err(RecvTimeoutError::Timeout) {
            let check = AssertUnwindSafe(|| live.unwind_if_revision_cancelled());
            if let Err(cancelled) = Cancelled::catch(check) {
                copy.trigger_cancellation();
                resume_unwind(Box::new(cancelled));
            }
        }
        result.join().unwrap_or_else(|panic| resume_unwind(panic))
    })
}

/// The files a rename can add an error to or change the meaning of.
///
/// A file that spells neither name is affected only by the name of an optional
/// parameter, which is part of the function's type: that checks every file.
fn affected_files(
    db: &ProjectDatabase,
    target: SymbolTarget<'_>,
    name: &str,
    new_name: &str,
) -> Vec<SourceFile> {
    let mut files = db.workspace_files();
    let mut is_parameter = false;
    if let SymbolTarget::Local { owner, binding, .. } = target {
        let (BindingKind::Parameter(at), BodyOwnerId::Function(func)) = (binding.kind, owner)
        else {
            return vec![owner.file(db)];
        };
        let defaults = &function_parameter_defaults(db, func).params;
        if defaults.get(at).is_some_and(Option::is_some) {
            return files;
        }
        is_parameter = true;
    }
    files.retain(|file| {
        let spells = |name| count_word(file.text(db), name) > 0;
        // Outside its own file, a parameter is only ever named as an argument.
        spells(name) || (!is_parameter && spells(new_name))
    });
    files
}

/// Every declaration an expression names, each by the file and index of its
/// name token, which a rename leaves alone (`None` if it has no source). Also
/// where the expression is.
type Reading = (Vec<Option<(SourceFile, TokenIdx)>>, TextRange);

/// The checker's reading of an expression, if it spells `only`.
fn reading(
    db: &ProjectDatabase,
    file: SourceFile,
    (key, scope): (ExprMetadataKey, FileScopeId),
    only: Option<&str>,
) -> Option<Reading> {
    let index = baml_compiler2_hir::file_semantic_index(db, file);
    let mut owner = owner_for_scope(db, index.scope_ids[scope.index() as usize])?;
    // The lambda or template that opened a scope.
    let opener = |scope| {
        let mut lambdas = index.lambda_scopes.iter();
        Some(lambdas.find(|(_, opened)| *opened == scope)?.0)
    };
    // Climb out of any lambdas to see which arena the expression is in.
    let mut outer = key.scope;
    while let ExprMetadataScope::Body(scope) = outer
        && let Some(lambda) = opener(scope)
    {
        outer = lambda.scope;
    }
    if let (ExprMetadataScope::ParameterDefault(scope), BodyOwnerId::Function(func)) =
        (outer, owner)
    {
        // A lambda's parameter has no default: writing one is an error.
        if opener(scope).is_some() {
            return None;
        }
        owner = BodyOwnerId::ParameterDefaults(func);
    }
    let body = body(db, owner);
    let exprs = &body.expr_body()?.exprs;
    let spells = |name: &str| match &exprs[key.expr] {
        Expr::Path(path) => path.iter().any(|segment| segment == name),
        Expr::MemberAccess { member, .. }
        | Expr::OptionalMemberAccess { member, .. }
        | Expr::QualifiedPath { member, .. } => member == name,
        Expr::Object { fields, .. } => fields
            .iter()
            .any(|field| field.syntax == PropertySyntax::Shorthand && field.name == name),
        _ => false,
    };
    if !only.is_none_or(spells) {
        return None;
    }
    let inference = infer_body(db, owner);

    // Whether the tag of a template passes its body the name read here.
    let supplies = |template: ExprMetadataKey| {
        if let Expr::Path(path) = &exprs[key.expr]
            && let Expr::Template { tag, .. } = &exprs[template.expr]
            && let TemplateTag::Custom { tag, .. } = tag
            && let Some(MemberResolution::Free { func }) = inference.member_resolutions.get(tag)
            && let DeclRef::Source(tag) = func
            && let Some(body) = function_signature(db, *tag).params.first()
            && let baml_type::Ty::Function { params, .. } = &body.ty
        {
            params
                .iter()
                .any(|param| param.name.as_ref() == path.first())
        } else {
            false
        }
    };
    let mut targets = Vec::new();
    if let Some(PathResolution::Local(binding)) = index.path_resolution(key) {
        let scopes = index.ancestor_scopes(scope).into_iter();
        // Such a name wins over a local declared outside the template.
        if !scopes
            .take_while(|scope| *scope != binding.scope)
            .filter_map(opener)
            .any(supplies)
        {
            targets.push(Some(SymbolTarget::Local {
                owner,
                owner_scope: scope,
                binding,
            }));
        }
    }
    if let Some(path) = inference.path_resolutions.get(&key.expr) {
        targets.push(match &path.base {
            PathBase::Global {
                binding: DeclRef::Source(it),
                ..
            } => Some(SymbolTarget::Item(DeclRef::Source(Definition::Let(*it)))),
            PathBase::Variant {
                enum_loc, variant, ..
            } => variant_target(db, *enum_loc, variant),
            PathBase::Global {
                binding: DeclRef::External(_),
                ..
            }
            | PathBase::Local => None,
        });
        targets.extend(
            path.resolutions()
                .map(|member| member_resolution_target(db, member)),
        );
    }
    let member = inference.member_resolutions.get(&key.expr);
    targets.extend(member.map(|member| member_resolution_target(db, member)));
    let declarations = targets.into_iter().map(|target| {
        let Location { file, range } = target_definition(db, target?)?;
        let token = find_token_at_offset(db, file, range.start())?;
        Some((file, token.idx()))
    });
    let span = body_source_map(db, owner)?.expr_span(key.expr);
    Some((declarations.collect(), span))
}

/// Refuse a type's `new_name` when the language, or a type parameter at one of
/// its uses, gives that name a meaning that wins over a type's.
fn check_type_name(
    db: &dyn baml_compiler2_hir::Db,
    kind: Definition<'_>,
    spans: &[Location],
    name: &str,
    new_name: &str,
) -> Result<(), RenameError> {
    // An enum's variants can stand in for a package's types in a pattern.
    let hides_package = matches!(kind, Definition::Enum(_))
        && path_package(db, kind.file(db).source_root(db), &Name::new(new_name)).is_some();
    if new_name == "Self"
        || baml_type::compiler_aliases::by_spelling(new_name).is_some()
        || hides_package
    {
        return Err(RenameError::Reserved {
            name: new_name.to_string(),
        });
    }
    for span in spans {
        let start = span.range.start();
        let is_head = find_token_at_offset(db, span.file, start)
            .is_some_and(|token| dotted_chain_to(&token).len() == 1);
        if is_head
            && type_names_in_scope_at(db, span.file, start)
                .iter()
                .any(|it| it.name == new_name && it.kind == TypeScopeNameKind::GenericParam)
        {
            return Err(captured(db, name, new_name, span.file, span.range));
        }
    }
    Ok(())
}

fn captured(
    db: &dyn baml_compiler2_hir::Db,
    name: &str,
    new_name: &str,
    file: SourceFile,
    range: TextRange,
) -> RenameError {
    RenameError::NameCaptured {
        name: name.to_string(),
        new_name: new_name.to_string(),
        at: file_and_line(db, file, range.start()),
    }
}

/// A position as a reader would look it up: `main.baml:3`.
fn file_and_line(db: &dyn baml_compiler2_hir::Db, file: SourceFile, offset: TextSize) -> String {
    let before = &file.text(db)[..usize::from(offset)];
    let line = before.matches('\n').count() + 1;
    format!("{}:{line}", file.path(db).file_name())
}

/// What a renameable position resolved to.
struct Renameable<'db> {
    /// The token under the cursor: what the editor highlights.
    cursor: Location,
    /// The name every edited span must currently spell.
    name: String,
    /// Every declaration the edit rewrites, deduplicated and all confirmed
    /// to live in the workspace.
    declarations: Vec<Location>,
    /// The group members whose references join the edit.
    symbols: Vec<SymbolTarget<'db>>,
}

/// The one gate both entry points pass, so `prepareRename` and `rename`
/// can never disagree about what is renameable.
fn renameable(
    db: &dyn baml_compiler2_hir::Db,
    file: SourceFile,
    offset: TextSize,
) -> Result<Renameable<'_>, RenameError> {
    let target = symbol_at(db, file, offset).ok_or(RenameError::NotASymbol)?;

    // The cursor must sit on the name itself — a rename replaces an
    // identifier, and nothing else is one.
    let token = find_token_at_offset(db, file, offset).ok_or(RenameError::NotASymbol)?;
    if !token.is_ident() {
        return Err(RenameError::NotASymbol);
    }
    let cursor = Location {
        file,
        range: token.range(),
    };
    let name = token.text().to_string();
    // What a name in a `quote` means is not known here.
    let is_quoted = (db.source_roots().roots(db).iter())
        .filter(|root| root.kind(db) == baml_base::SourceRootKind::Workspace)
        .flat_map(|root| root.files(db))
        .any(|file| is_in_quote(&baml_parser::typed_tree(db, *file), &name));
    if is_quoted {
        return Err(RenameError::IncompleteReferences {
            kind: "something with a name that is in a `quote`",
        });
    }

    // A served package's row has no source to rewrite. The group builder
    // would report it the same way (a name outside the workspace); refusing
    // here keeps the row out of the declaration loop below, which filters
    // out a symbol without a declaration rather than refusing it.
    if let SymbolTarget::Item(DeclRef::External(_)) = target {
        return Err(RenameError::NotInWorkspace { name });
    }

    // The group first: a served package's row member has no declaration
    // location at all, and the group builder is where that is reported as
    // what it is — a name outside the workspace — rather than as "no
    // symbol here". Only then must the cursor's own declaration exist.
    let group = rename_group(db, file, target)?;
    let cursor_declaration = target_definition(db, target).ok_or(RenameError::NotASymbol)?;
    debug_assert!(
        group.symbols.contains(&target),
        "a rename group always contains the symbol it was built for; \
         without it the edit renames everything EXCEPT what the cursor points at"
    );

    // EVERY declaration, not just the cursor's. A workspace `implements`
    // block can fill a stdlib interface's slot, and the slot's declaration
    // is then read-only source shared by every other implementor —
    // checking only the name under the cursor would have rewritten the
    // standard library.
    let mut declarations: Vec<Location> = Vec::new();
    for declaration in group
        .symbols
        .iter()
        .filter_map(|&symbol| target_definition(db, symbol))
        .chain(group.extra_declarations)
    {
        if declaration.file.source_root(db).kind(db) != baml_base::SourceRootKind::Workspace {
            return Err(RenameError::NotInWorkspace { name });
        }
        if !declarations.contains(&declaration) {
            declarations.push(declaration);
        }
    }
    debug_assert!(
        declarations.contains(&cursor_declaration),
        "the cursor's own declaration is always in the edit"
    );

    Ok(Renameable {
        cursor,
        name,
        declarations,
        symbols: group.symbols,
    })
}

/// Whether a `quote` in the file has the name.
fn is_in_quote(tree: &FileTree, name: &str) -> bool {
    tree.arenas()
        .ids::<QuoteExpr>()
        .flat_map(|quote| baml_syntax::index::descendants(tree, quote.node_id()))
        .any(|node| match node.typed() {
            AnyId::Name(id) => tree.token_text(tree.get(id).token.idx) == name,
            _ => false,
        })
}

// ── the rename group ─────────────────────────────────────────────────────────

/// Everything one rename must edit, before references are searched.
///
/// Most of it is symbols — things with a declaration of their own AND
/// references to find. The rest is declaration spans that are not symbols:
/// an `implements` block's `field as class_field` link names the
/// interface's field and the class's field, but declares neither.
struct RenameGroup<'db> {
    symbols: Vec<SymbolTarget<'db>>,
    extra_declarations: Vec<Location>,
}

impl<'db> RenameGroup<'db> {
    /// A symbol that answers for itself.
    fn solo(target: SymbolTarget<'db>) -> Self {
        RenameGroup {
            symbols: vec![target],
            extra_declarations: Vec::new(),
        }
    }
}

/// Every declaration the language forces to share `target`'s spelling, or
/// why a correct rename cannot be produced.
///
/// An interface member's name is not a local choice. The compiler pairs an
/// `implements` block's members with the interface's BY NAME and rejects
/// every mismatch — a method the impl omits is `MissingInterfaceMethod`,
/// one it adds is `UnknownInterfaceMember`, an unsatisfied field is
/// `MissingInterfaceField` — so the interface's declaration and every
/// impl's must move together or the program stops compiling. That makes
/// this group a compiler rule rather than a heuristic, which is the only
/// basis on which a rename may edit a file the cursor is not in.
///
/// The refusals are measured gaps, not caution:
///
/// - An enum VARIANT is found in expression position (`Status.Active`) but
///   not in a match *type pattern* (`Status.Active =>`): inference records
///   pattern types and no per-name pattern resolutions. Closing it is a
///   compiler-side pattern-resolution record.
/// - An ASSOCIATED TYPE's declarations are all reachable here (the
///   interface's `type Item` and each impl's `type Item = …`), but its
///   references live in TYPE positions — `Self.Item`, `T.Item` — which
///   carry no per-node resolution record at all, the same record-less
///   class as match type-patterns. The declarations alone are not a
///   rename.
fn rename_group<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    anchor: SourceFile,
    target: SymbolTarget<'db>,
) -> Result<RenameGroup<'db>, RenameError> {
    match target {
        SymbolTarget::Item(_) | SymbolTarget::Local { .. } => Ok(RenameGroup::solo(target)),
        SymbolTarget::Variant { .. } => Err(RenameError::IncompleteReferences {
            kind: "an enum variant",
        }),
        SymbolTarget::AssociatedType { .. } => Err(RenameError::IncompleteReferences {
            kind: "an associated type",
        }),
        // A method's group is decided by its OWNER, not its kind: a
        // class-inherent method answers for itself (a class method can
        // never satisfy an interface — the compiler reports
        // `MissingInterfaceMethod` even when the names match), while an
        // interface's and an impl's are two views of one slot.
        SymbolTarget::Method {
            func: DeclRef::Source(func),
        } => match item_data::method_owner(db, func) {
            None | Some(MethodOwner::Class(_)) => Ok(RenameGroup::solo(target)),
            Some(MethodOwner::Interface(iface)) => {
                let name = &item_data::function_data(db, func).name;
                Ok(interface_method_group(db, anchor, iface, name))
            }
            Some(MethodOwner::Impl(block)) => {
                // Normalize to the slot the impl is filling. A block whose
                // header does not resolve names no interface, so there is
                // nothing to keep in step with and nothing to search from.
                let iface =
                    block_interface(db, block).ok_or(RenameError::IncompleteReferences {
                        kind: "a method of an `implements` block whose interface does not resolve",
                    })?;
                let name = &item_data::function_data(db, func).name;
                Ok(interface_method_group(db, anchor, iface, name))
            }
        },
        SymbolTarget::Field {
            class: DeclRef::Source(class),
            field_index,
        } => class_field_group(db, class, field_index),
        SymbolTarget::InterfaceField {
            iface: DeclRef::Source(iface),
            field_index,
        } => interface_field_group(db, anchor, iface, field_index),
        // A served package's rows are dependency declarations: read-only
        // context with no source to rewrite.
        SymbolTarget::Method {
            func: DeclRef::External(func),
        } => Err(RenameError::NotInWorkspace {
            name: extern_function_row(db, func).name.to_string(),
        }),
        SymbolTarget::Field {
            class: DeclRef::External(class),
            field_index,
        } => Err(RenameError::NotInWorkspace {
            name: extern_class_row(db, class)
                .body
                .fields()
                .get(field_index)
                .map(|(name, ..)| name.to_string())
                .ok_or(RenameError::NotASymbol)?,
        }),
        SymbolTarget::InterfaceField {
            iface: DeclRef::External(iface),
            field_index,
        } => Err(RenameError::NotInWorkspace {
            name: extern_interface_row(db, iface)
                .fields
                .get(field_index)
                .map(|(name, ..)| name.to_string())
                .ok_or(RenameError::NotASymbol)?,
        }),
    }
}

/// One interface method slot: the interface's own declaration plus every
/// `implements` block's override of it.
fn interface_method_group<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    anchor: SourceFile,
    iface: InterfaceLoc<'db>,
    name: &Name,
) -> RenameGroup<'db> {
    // The interface's own declaration. `methods` holds required and default
    // alike as real items, so this is one lookup rather than two views.
    let mut symbols: Vec<SymbolTarget<'db>> = item_data::interface_data(db, iface)
        .methods
        .iter()
        .filter(|&&func| item_data::function_data(db, func).name == *name)
        .map(|&func| SymbolTarget::Method {
            func: DeclRef::Source(func),
        })
        .collect();
    for block in impls_of(db, anchor, iface) {
        symbols.extend(
            item_data::impl_block_data(db, block)
                .methods
                .iter()
                .filter(|&&func| item_data::function_data(db, func).name == *name)
                .map(|&func| SymbolTarget::Method {
                    func: DeclRef::Source(func),
                }),
        );
    }
    RenameGroup {
        symbols,
        extra_declarations: Vec::new(),
    }
}

/// One interface field: its declaration plus the interface-field side of
/// every `field as class_field` link that satisfies it.
///
/// A class may also satisfy a field by declaring one of the same name with
/// no link at all, which couples the two spellings with no token to
/// rewrite — see [`RenameError::ImplicitInterfaceField`].
fn interface_field_group<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    anchor: SourceFile,
    iface: InterfaceLoc<'db>,
    field_index: usize,
) -> Result<RenameGroup<'db>, RenameError> {
    let iface_data = item_data::interface_data(db, iface);
    let name = iface_data
        .fields
        .get(field_index)
        .map(|field| field.name.clone())
        .ok_or(RenameError::NotASymbol)?;

    let mut extra_declarations = Vec::new();
    for block in impls_of(db, anchor, iface) {
        let data = item_data::impl_block_data(db, block);
        let source_map = item_data::impl_block_source_map(db, block);
        let mut linked = false;
        for (index, link) in data.field_links.iter().enumerate() {
            if link.interface_field != name {
                continue;
            }
            linked = true;
            if let Some(spans) = source_map.field_links.get(index) {
                extra_declarations.push(Location {
                    file: block.file(db),
                    range: spans.interface_field_span,
                });
            }
        }
        if linked {
            continue;
        }
        // No link, so the obligation is being met by a class field of the
        // same name — unless the class has none, in which case the program
        // already fails `MissingInterfaceField` and nothing is coupled to
        // this spelling.
        let satisfied_by_spelling =
            item_data::impl_enclosing_class(db, block).is_some_and(|class| {
                item_data::class_data(db, class)
                    .fields
                    .iter()
                    .any(|field| field.name == name)
            });
        if satisfied_by_spelling {
            return Err(RenameError::ImplicitInterfaceField {
                interface: iface_data.name.to_string(),
                field: name.to_string(),
            });
        }
    }
    Ok(RenameGroup {
        symbols: vec![SymbolTarget::InterfaceField {
            iface: DeclRef::Source(iface),
            field_index,
        }],
        extra_declarations,
    })
}

/// One class field: its declaration plus the class-field side of every
/// `field as class_field` link that names it.
///
/// A field-bearing interface can only be implemented in the class body
/// (`OutOfBodyImplementsInClassOnlyInterface`, E0126), so the `implements` blocks in the
/// class's own file are the complete set of links that can name this field
/// — no search of other files can add one.
fn class_field_group<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    class: ClassLoc<'db>,
    field_index: usize,
) -> Result<RenameGroup<'db>, RenameError> {
    let name = item_data::class_data(db, class)
        .fields
        .get(field_index)
        .map(|field| field.name.clone())
        .ok_or(RenameError::NotASymbol)?;

    let mut extra_declarations = Vec::new();
    for block in class_impls(db, class) {
        let data = item_data::impl_block_data(db, block);
        let source_map = item_data::impl_block_source_map(db, block);
        let mut linked = false;
        for (index, link) in data.field_links.iter().enumerate() {
            if link.class_field != name {
                continue;
            }
            linked = true;
            if let Some(spans) = source_map.field_links.get(index) {
                extra_declarations.push(Location {
                    file: block.file(db),
                    range: spans.class_field_span,
                });
            }
        }
        if linked {
            continue;
        }
        // No link names this field — but the interface may still be leaning
        // on it, because a class field satisfies an interface field of the
        // same name with nothing written down (`MissingInterfaceField`
        // fires the moment the spellings diverge).
        let Some(iface) = block_interface(db, block) else {
            continue;
        };
        let iface_data = item_data::interface_data(db, iface);
        if iface_data.fields.iter().any(|field| field.name == name) {
            return Err(RenameError::ImplicitInterfaceField {
                interface: iface_data.name.to_string(),
                field: name.to_string(),
            });
        }
    }
    Ok(RenameGroup {
        symbols: vec![SymbolTarget::Field {
            class: DeclRef::Source(class),
            field_index,
        }],
        extra_declarations,
    })
}

/// The `implements` blocks belonging to `class` — in-body, and the
/// out-of-body ones the lowering attaches to it.
fn class_impls<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    class: ClassLoc<'db>,
) -> Vec<ImplLoc<'db>> {
    item_data::file_impls(db, class.file(db))
        .iter()
        .copied()
        .filter(|&block| item_data::impl_enclosing_class(db, block) == Some(class))
        .collect()
}

/// The interface an `implements` block implements, or `None` when its
/// header does not resolve to one written in source (a served one cannot be
/// renamed from here).
fn block_interface<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    block: ImplLoc<'db>,
) -> Option<InterfaceLoc<'db>> {
    match baml_compiler2_hir_ty::interfaces::impl_data(db, block)
        .as_ref()
        .ok()?
        .interface
    {
        DeclRef::Source(interface) => Some(interface),
        DeclRef::External(_) => None,
    }
}

/// Every `implements` block naming `iface`, from every workspace
/// viewpoint.
///
/// An impl in one workspace root of an interface declared in another is
/// visible from the first and not the second, so a single viewpoint would
/// miss it — this is the scope [`crate::usages_at`] searches, expressed as
/// viewpoints.
fn impls_of<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    anchor: SourceFile,
    iface: InterfaceLoc<'db>,
) -> Vec<ImplLoc<'db>> {
    let mut viewers: Vec<baml_base::SourceRoot> =
        baml_compiler2_hir::package::workspace_roots(db).clone();
    let anchor_root = anchor.source_root(db);
    if !viewers.contains(&anchor_root) {
        viewers.push(anchor_root);
    }

    let mut blocks = Vec::new();
    for viewer in viewers {
        for &block in baml_compiler2_hir_ty::impls::impls_naming_interface(db, viewer, iface) {
            if !blocks.contains(&block) {
                blocks.push(block);
            }
        }
    }
    blocks
}

/// The source text a span covers, or `None` when the span is not inside its
/// file (which a correct search never produces).
fn span_text<'db>(db: &'db dyn baml_compiler2_hir::Db, span: &Location) -> Option<&'db str> {
    span.file
        .text(db)
        .get(std::ops::Range::<usize>::from(span.range))
}

#[cfg(test)]
mod tests {
    use std::{panic::AssertUnwindSafe, time::Duration};

    use baml_db::ProjectDatabase;
    use salsa::{Cancelled, Database};

    use super::{RenameError, on_copy, prepare_rename, rename};
    use crate::test_support::{CursorTest, TestDbExt};

    /// Every kind of symbol, spelled every way the grammar allows, so the
    /// rename set can be compared against the source rather than assumed.
    const FIXTURE: &str = r#"enum Status {
    Active
    Done
}

class Box<T> {
    item: T
    tag: Status

    function get(self) -> T throws never { self.item }
}

interface Shows {
    function show(self) -> string throws never
}

implement Shows for Box<int> {
    function show(self) -> string throws never { "b" }
}

function make(tag: Status) -> Box<int> throws never {
    Box { item: 1, tag: tag }
}

function use_it(b: Box<int>, s: Status) -> string throws never {
    let inner: Box<int> = b;
    let g = inner.get();
    let t = inner.tag;
    let a = Status.Active;
    inner.show()
}
"#;

    /// A fixture cursor placed on the first `name` at or after `marker`.
    fn at(marker: &str, name: &str) -> CursorTest {
        let start = FIXTURE
            .find(marker)
            .unwrap_or_else(|| unreachable!("fixture contains {marker:?}"));
        let name_at = FIXTURE[start..]
            .find(name)
            .unwrap_or_else(|| unreachable!("{marker:?} is followed by {name:?}"))
            + start;
        CursorTest::new(&format!(
            "{}<[CURSOR]{}",
            &FIXTURE[..name_at],
            &FIXTURE[name_at..]
        ))
    }

    fn spans(test: &CursorTest, new_name: &str) -> Result<Vec<String>, RenameError> {
        rename(&test.db, test.cursor.file, test.cursor.offset, new_name).map(|spans| {
            spans
                .iter()
                .map(|span| test.format_file_range(span.file, span.range))
                .collect()
        })
    }

    /// The invariant the whole feature rests on: an edit only ever replaces
    /// text that currently spells the old name. A span covering a whole
    /// declaration rather than its name token would corrupt the file, so it
    /// is checked for every renameable kind rather than spot-checked.
    #[test]
    fn every_edited_span_spells_the_name_being_replaced() {
        for (marker, name) in [
            ("enum Status", "Status"),
            ("class Box<T>", "Box"),
            ("\n    item: T", "item"),
            ("function get(self)", "get"),
            ("interface Shows", "Shows"),
            ("function make(tag", "make"),
            ("let inner: Box<int>", "inner"),
            ("function use_it(b:", "b"),
            ("let g = inner.get", "g"),
        ] {
            let test = at(marker, name);
            let edits = rename(&test.db, test.cursor.file, test.cursor.offset, "renamed")
                .unwrap_or_else(|error| unreachable!("`{name}` is renameable: {error}"));
            assert!(!edits.is_empty(), "`{name}` has at least its declaration");
            let text = test.cursor.file.text(&test.db);
            for edit in &edits {
                assert_eq!(
                    &text[edit.range], name,
                    "a rename of `{name}` would have rewritten other source"
                );
            }
        }
    }

    #[test]
    fn an_item_rename_covers_its_declaration_and_every_use() {
        let test = at("enum Status", "Status");
        let edits = spans(&test, "State").expect("an enum is renameable");
        // Declaration, the field's type, both parameter types, and the
        // qualifier of `Status.Active`.
        assert_eq!(
            edits,
            vec![
                "test.baml:1:6",
                "test.baml:8:10",
                "test.baml:21:20",
                "test.baml:25:33",
                "test.baml:29:13",
            ],
            "got {edits:?}"
        );
    }

    #[test]
    fn a_member_rename_adds_the_declaration_the_search_leaves_out() {
        // `usages_at` returns a member's uses but not its declaration, so
        // the union is what makes this complete.
        let test = at("\n    item: T", "item");
        let edits = spans(&test, "value").expect("a class field is renameable");
        assert!(
            edits.contains(&"test.baml:7:5".to_string()),
            "the field's own declaration is edited: {edits:?}"
        );
        assert!(
            edits.contains(&"test.baml:10:49".to_string())
                && edits.contains(&"test.baml:22:11".to_string()),
            "`self.item` and the constructor key are edited: {edits:?}"
        );
    }

    #[test]
    fn a_local_rename_stays_inside_its_function() {
        let test = at("let inner: Box<int>", "inner");
        let edits = spans(&test, "boxed").expect("a local is renameable");
        assert_eq!(edits.len(), 4, "declaration plus three uses: {edits:?}");
    }

    /// The refusals. Each is a measured gap in the reference search, so a
    /// rename that silently half-applied is what these prevent.
    #[test]
    fn kinds_whose_references_are_incomplete_are_refused() {
        let test = at("\n    Active", "Active");
        assert_eq!(
            rename(&test.db, test.cursor.file, test.cursor.offset, "other"),
            Err(RenameError::IncompleteReferences {
                kind: "an enum variant"
            })
        );
        // `prepareRename` refuses too, so the editor greys F2 out rather
        // than failing after the reader has typed a new name.
        assert!(prepare_rename(&test.db, test.cursor.file, test.cursor.offset).is_err());

        // An associated type's DECLARATIONS are all reachable, but its
        // references live in type positions that record no resolution.
        let assoc = CursorTest::new(
            r#"interface Holds {
    type <[CURSOR]Item
    function get(self) -> Self.Item throws never
}
"#,
        );
        assert_eq!(
            rename(&assoc.db, assoc.cursor.file, assoc.cursor.offset, "Elem"),
            Err(RenameError::IncompleteReferences {
                kind: "an associated type"
            })
        );
    }

    #[test]
    fn a_name_in_a_quote_is_refused() {
        let test = CursorTest::new(
            r#"class Pair {
    <[CURSOR]left: int
}
macro function a(f: ast.Function) -> ast.Item[] {
    [f.with_body(quote { Pair { left: 1 }.left })]
}
"#,
        );
        assert!(prepare_rename(&test.db, test.cursor.file, test.cursor.offset).is_err());
    }

    /// An interface method and every `implements` block's override of it are
    /// one name as far as the compiler is concerned: omit the override and
    /// the impl fails `MissingInterfaceMethod`, rename only the override and
    /// it fails `UnknownInterfaceMember`. So all three entry points — the
    /// interface's declaration, an impl's, and a call — produce the SAME
    /// edit, and it covers both implementations.
    #[test]
    fn an_interface_method_renames_with_every_implementation() {
        const SRC: &str = r#"interface Shows {
    function show(self) -> string throws never
}

class B { v: int }

implement Shows for B {
    function show(self) -> string throws never { "b" }
}

class C { v: int }

implement Shows for C {
    function show(self) -> string throws never { "c" }
}

function call(b: B, s: Shows) -> string throws never { b.show() + s.show() }
"#;
        let edits = |marked: String| -> Vec<String> {
            let test = CursorTest::new(&marked);
            let mut spans: Vec<String> =
                rename(&test.db, test.cursor.file, test.cursor.offset, "render")
                    .unwrap_or_else(|error| unreachable!("an interface method renames: {error}"))
                    .iter()
                    .map(|span| test.format_file_range(span.file, span.range))
                    .collect();
            spans.sort();
            spans
        };

        let from_interface =
            edits(SRC.replacen("    function show", "    function <[CURSOR]show", 1));
        assert_eq!(
            from_interface,
            vec![
                // Sorted as text: impl C's override, both calls, the
                // interface's declaration, impl B's override.
                "test.baml:14:14",
                "test.baml:17:58",
                "test.baml:17:69",
                "test.baml:2:14",
                "test.baml:8:14",
            ],
            "got {from_interface:?}"
        );

        let from_impl = edits(SRC.replace(
            "for B {\n    function show",
            "for B {\n    function <[CURSOR]show",
        ));
        assert_eq!(from_impl, from_interface, "an impl names the same slot");

        let from_call = edits(SRC.replace("b.show()", "b.<[CURSOR]show()"));
        assert_eq!(from_call, from_interface, "a call names the same slot");
    }

    /// A class field that an `implements` block links to an interface field
    /// carries a second declaration — the class-field side of
    /// `iface_field as class_field`. Missing it left the link naming a field
    /// that no longer existed (`UnknownClassFieldInInterfaceLink`), which is
    /// exactly the half-applied rename this module exists to prevent.
    #[test]
    fn a_class_field_rename_covers_the_interface_link_that_names_it() {
        let test = CursorTest::new(
            r#"interface Named { name: string }

class P {
    <[CURSOR]label: string

    implements Named {
        name as label
    }
}

function read(p: P) -> string throws never { p.label }
"#,
        );
        let mut edits: Vec<String> =
            rename(&test.db, test.cursor.file, test.cursor.offset, "caption")
                .expect("a class field is renameable")
                .iter()
                .map(|span| test.format_file_range(span.file, span.range))
                .collect();
        edits.sort();
        assert_eq!(
            edits,
            vec![
                // The declaration, the `as` side of the link, and the read.
                "test.baml:11:48",
                "test.baml:4:5",
                "test.baml:7:17",
            ],
            "got {edits:?}"
        );
    }

    /// The interface side of the same link moves with the interface's own
    /// field declaration, and with every read through the interface.
    #[test]
    fn an_interface_field_rename_covers_its_links_and_reads() {
        let test = CursorTest::new(
            r#"interface Named {
    <[CURSOR]name: string
    function greet(self) -> string throws never { self.name }
}

class P {
    label: string

    implements Named {
        name as label
    }
}

function read(n: Named) -> string throws never { n.name }
"#,
        );
        let mut edits: Vec<String> =
            rename(&test.db, test.cursor.file, test.cursor.offset, "title")
                .expect("an interface field with explicit links is renameable")
                .iter()
                .map(|span| test.format_file_range(span.file, span.range))
                .collect();
        edits.sort();
        assert_eq!(
            edits,
            vec![
                // The declaration, `self.name`, the link's interface side,
                // and `n.name`.
                "test.baml:10:9",
                "test.baml:14:52",
                "test.baml:2:5",
                "test.baml:3:56",
            ],
            "got {edits:?}"
        );
    }

    /// A class field with no link satisfies a same-named interface field by
    /// SPELLING — nothing is written down, so there is no token to carry the
    /// new name and no correct edit to make. Both ends refuse, and the
    /// message says what to write first.
    #[test]
    fn a_field_coupled_by_spelling_alone_is_refused() {
        const SRC: &str = r#"interface Named {
    name: string
}

class P {
    name: string

    implements Named {}
}
"#;
        for marked in [
            // The class's field...
            SRC.replace(
                "\n    name: string\n\n    implements",
                "\n    <[CURSOR]name: string\n\n    implements",
            ),
            // ...and the interface's.
            SRC.replacen("    name: string", "    <[CURSOR]name: string", 1),
        ] {
            let test = CursorTest::new(&marked);
            let error = rename(&test.db, test.cursor.file, test.cursor.offset, "title")
                .expect_err("spelling-only coupling has no token to rewrite");
            assert_eq!(
                error,
                RenameError::ImplicitInterfaceField {
                    interface: "Named".to_string(),
                    field: "name".to_string(),
                }
            );
            assert!(
                error.to_string().contains("name as name"),
                "the message names the link to write: {error}"
            );
        }
    }

    /// The property the whole feature claims, checked by EXECUTION rather
    /// than by trusting a span set: apply the edits and the program still
    /// compiles. Every position in this fixture that F2 accepts is renamed
    /// and re-checked, so a group that misses a coupled declaration fails
    /// here with the compiler's own diagnostic.
    #[test]
    fn applying_a_rename_leaves_the_program_compiling() {
        const SRC: &str = r#"interface Named {
    name: string
    function greet(self) -> string throws never { self.name }
}

interface Shows {
    function show(self) -> string throws never
}

class P {
    label: string

    implements Named {
        name as label
    }

    implements Shows {
        function show(self) -> string throws never { self.label }
    }
}

class Q { v: int }

implement Shows for Q {
    function show(self) -> string throws never { "q" }
}

function read(p: P, n: Named, s: Shows) -> string throws never {
    p.label + n.name + s.show() + p.greet()
}
"#;
        // Each is a distinct member of a rename group: an interface field,
        // the class field its link names, an interface method with two
        // implementations, and one of those implementations.
        for (marker, old) in [
            ("    name: string", "name"),
            ("    label: string", "label"),
            ("    function show(self) -> string throws never\n", "show"),
            ("implement Shows for Q {\n    function show", "show"),
            ("    function greet", "greet"),
        ] {
            let start = SRC
                .find(marker)
                .unwrap_or_else(|| unreachable!("fixture contains {marker:?}"));
            let at = SRC[start..]
                .find(old)
                .unwrap_or_else(|| unreachable!("{marker:?} is followed by {old:?}"))
                + start;
            let test = CursorTest::new(&format!("{}<[CURSOR]{}", &SRC[..at], &SRC[at..]));

            let new_name = format!("{old}_renamed");
            let mut edits = rename(&test.db, test.cursor.file, test.cursor.offset, &new_name)
                .unwrap_or_else(|error| unreachable!("`{old}` at {marker:?} renames: {error}"));
            // Apply back to front so earlier offsets stay valid.
            edits.sort_by_key(|span| std::cmp::Reverse(span.range.start()));
            let mut edited = SRC.to_string();
            for span in &edits {
                edited.replace_range(std::ops::Range::<usize>::from(span.range), &new_name);
            }

            let mut db = baml_db::ProjectDatabase::default();
            let root = std::path::Path::new("/rename-check");
            db.workspace(root);
            db.file(root.join("test.baml"), &edited);
            let errors: Vec<String> = baml_db::testing::check_user_files(&db)
                .iter()
                .filter(|diagnostic| {
                    diagnostic.severity == baml_db::baml_compiler_diagnostics::Severity::Error
                })
                .map(|diagnostic| format!("{:?}: {}", diagnostic.id, diagnostic.message))
                .collect();
            assert!(
                errors.is_empty(),
                "renaming `{old}` to `{new_name}` broke the program: {errors:?}\n{edited}"
            );
        }
    }

    /// Tagged templates, appended to every case below. `hello` supplies `name`
    /// to its template and `plain` supplies nothing.
    const TAGS: &str = r#"
//baml:tagged_string
function hello(body: (name: string) -> baml.TaggedString) -> string { body("Ada").parts[0] }
//baml:tagged_string
function plain(body: () -> baml.TaggedString) -> string { body().parts[0] }
"#;

    /// Rename at the cursor of every case in `table`. A case is a line
    /// `=> new names | expected | why`, then its source. `expected` is `OK` or
    /// part of the refusal's message. A line `--- path` starts another file.
    fn check_cases(table: &str) {
        for case in table.trim_start_matches("\n=> ").split("\n=> ") {
            let (header, src) = case.split_once('\n').expect("a header line");
            let header: Vec<_> = header.split(" | ").collect();
            let mut files = src.split("\n--- ");
            let mut test = CursorTest::builder();
            test.source("test.baml", &format!("{}\n{TAGS}", files.next().unwrap()));
            for file in files {
                let (path, src) = file.split_once('\n').expect("a path line");
                test.source(path, src);
            }
            let test = test.build();
            for new_name in header[0].split(", ") {
                let got = rename(&test.db, test.cursor.file, test.cursor.offset, new_name)
                    .map_or_else(|error| error.to_string(), |_| "OK".to_string());
                assert!(
                    got.contains(header[1]),
                    "{header:?} {new_name}: {got}\n{src}"
                );
            }
        }
    }

    /// The refusal says where the trouble is. Most of these programs would
    /// still compile after the rename, and do something else.
    #[test]
    fn a_new_name_that_changes_or_breaks_a_use_is_refused() {
        check_cases(
            r#"
=> max | test.baml:2 | a parameter hides a constant in a body
const <[CURSOR]LIMIT: int = 100;
function f(max: int, n: int) -> int { if (n > LIMIT) { max } else { n } }
=> a | test.baml:2 | a parameter hides a constant in a parameter default
const <[CURSOR]K: int = 7;
function f(a: int, b: int = K) -> int { a + b }
=> a | test.baml:3 | a local takes over uses of a parameter
function f(a: int) -> int {
    let <[CURSOR]b = a + 1;
    a * 10 + b
}
=> b | test.baml:3 | a later local takes over uses of an earlier one
function f() -> int {
    let <[CURSOR]a = 1; let b = 2;
    a * 10 + b
}
=> y | test.baml:2 | a lambda's parameter takes over
function f(<[CURSOR]x: int) -> int {
    let g = (y: int) -> int { x * 10 + y }; g(2)
}
=> x | test.baml:2 | a match arm's binding takes over
function f(x: int, y: int | string) -> int {
    match (y) { let <[CURSOR]k: int => x + k, _ => 0 }
}
=> K, baml | test.baml:4 | a local hides an item or a package
const K: int = 7;
function f() -> int {
    let <[CURSOR]x = 1;
    x * 10 + K + baml.Int.max_value()
}
=> T | test.baml:2 | a type parameter hides a class in a type
class <[CURSOR]Foo { a: int }
function f<T>(x: T, y: Foo) -> int { y.a }
=> T | test.baml:2 | a type parameter hides a class before a `.`
class <[CURSOR]Foo { function make() -> int { 3 } }
function f<T>(x: T) -> int { Foo.make() }
=> T | test.baml:2 | an interface's type parameter hides a class
class <[CURSOR]Foo { a: int }
interface I<T> { function m(self, x: T, y: Foo) -> int throws never }
=> U | test.baml:5 | a class's type parameter hides a class in an `implements`
class <[CURSOR]Foo { a: int }
interface I { function m(self, f: Foo) -> int throws never }
class Q<U> {
    u: U
    implements I { function m(self, f: Foo) -> int throws never { f.a } }
}
=> role, ctx | test.baml:2 | a prompt has names of its own
function <[CURSOR]persona(kind: string) -> string { kind }
function ask(q: string) -> string { let p = ai.prompt`${persona("user")} ${q}`; q }
=> name | test.baml:2 | the tag's name hides a constant
const <[CURSOR]greeting: string = "Hi";
function f() -> string { hello`<${greeting}>` }
=> name | test.baml:1 | the tag's name hides a parameter
function f(<[CURSOR]greeting: string) -> string { hello`<${greeting}>` }
=> name | test.baml:2 | the same, in a lambda in the template
const <[CURSOR]greeting: string = "Hi";
function f() -> string { hello`<${((x: string) -> string { greeting + x })("!")}>` }
=> name | test.baml:2 | the same, in a nested template
const <[CURSOR]greeting: string = "Hi";
function f() -> string { hello`${plain`${greeting}`}` }
=> name | test.baml:2 | the same, in a constant
const <[CURSOR]greeting: string = "Hi";
const z: string = hello`${greeting}`;
=> name | test.baml:2 | the same, in a parameter default
const <[CURSOR]greeting: string = "Hi";
function f(a: string = hello`${greeting}`) -> string { a }
=> two | duplicate function `two` | already declared
function <[CURSOR]one() -> int { 1 }
function two() -> int { 2 }
=> two | `two` defined 2 times | already declared: types and values share names
class <[CURSOR]Foo { a: int }
function two() -> int { 2 }
=> a | test.baml:2 | a lambda's own parameter takes over
function f(a: int) -> int {
    let g = (<[CURSOR]x: int) -> int { x + a }; g(1)
}
=> a | duplicate parameter `a` | already declared: two parameters
function f(a: int, <[CURSOR]b: int) -> int { 1 }
=> baml | test.baml:2 | an item hides a package its namespace uses
function <[CURSOR]one() -> int { 1 }
function f(d: baml.time.Duration) -> int { 1 }
=> root | `root` is the path to this package | no item can be `root`
function <[CURSOR]one() -> int { 1 }
=> m | missing required argument `m` | the search misses named arguments
function f(<[CURSOR]n: int) -> int { n }
function g() -> int { f(n = 5) }
=> n | has no field `n` | the search misses field shorthands
class P { name: string }
function f(<[CURSOR]name: string) -> P { P { name } }
=> y | has no field `x` | the search misses class patterns
class P { <[CURSOR]x: int }
function f(p: P) -> int { match (p) { P { x: let q } => q } }
=> b | test.baml:2 | a field shorthand sets another field
class K { a: int?, b: int? }
function f(<[CURSOR]a: int) -> K { K { a } }
=> trace | `trace` already | an enum hides a package in a pattern
enum <[CURSOR]Zed { SpanError, Other }
=> pad | use.baml:1 | a file with neither name: optional parameters are matched by name
function fmt(v: string, <[CURSOR]prefix: string = "[") -> string { prefix + v }
--- types.baml
type Render = (v: string, prefix?: string) -> string throws never
function takes(r: Render) -> string { r("a") }
--- use.baml
function go() -> string { takes(fmt) }
=> string | `string` already | the language reads its own types first
class <[CURSOR]Foo { a: int }
function f(x: Foo | int) -> bool { x is Foo }
=> pad | test.baml:4 | an error it fixes does not hide the same error elsewhere
function fmt(v: string, <[CURSOR]prefix: string = "[") -> string { prefix + v }
function takes_prefix(r: (v: string, prefix?: string) -> string throws never) -> string { r("a") }
function takes_pad(r: (v: string, pad?: string) -> string throws never) -> string { r("a") }
function go() -> string { takes_prefix(fmt) + takes_pad(fmt) }
=> default | test.baml:3 | the language reads `default` first
const <[CURSOR]K: P = P { };
interface I { function m(self) -> int throws never { 1 } }
class C { implements I { function m(self) -> int throws never { K.m() } } }
class P { function m(self) -> int throws never { 2 } }"#,
        );
    }

    /// The new name may exist somewhere, but no use changes meaning.
    #[test]
    fn a_new_name_that_changes_no_use_is_allowed() {
        check_cases(
            r#"
=> z | OK | a lambda's own parameter, beside one of the function's
function f(a: int) -> int {
    let g = (<[CURSOR]x: int) -> int { x + a }; g(1)
}
=> x, n, k | OK | its own name, another function's parameter, an item not used here
function f(<[CURSOR]x: int) -> int { x }
function g(n: int) -> int { n }
function k() -> int { 7 }
=> b | OK | a sibling block's local
function f(c: bool) -> int { if (c) { let <[CURSOR]a = 1; a } else { let b = 2; b } }
=> a | OK | shadowing a parameter that is not used again
function f(a: int) -> int { let <[CURSOR]b = a + 1; b }
=> status | OK | a local never hides a type
class <[CURSOR]Status { a: int }
function f(status: Status) -> int { status.a }
=> max | OK | nor a qualified path
const <[CURSOR]LIMIT: int = 100;
function f(max: int) -> int { max + root.LIMIT }
=> a | OK | nor a member
class P { a: int }
function f(p: P) -> int { let <[CURSOR]x = 1; x + p.a }
=> T, log | OK | nor does a type parameter hide a function; no path here uses package `log`
function <[CURSOR]one() -> int { 1 }
function f<T>(x: T) -> int { let run = one; run() + one() }
=> voice | OK | a helper a prompt calls
function <[CURSOR]persona(kind: string) -> string { kind }
function ask(q: string) -> string { let p = ai.prompt`${persona("user")} ${q}`; q }
=> z | OK | a field spelled like the item is not a use of it
function <[CURSOR]tags() -> int { 1 }
class C { tags: int }
function f(c: C) -> int { c.tags + tags() }
=> name | OK | a local inside the template wins over the tag's name
function f() -> string { hello`<${let <[CURSOR]x = "Hi";}${x}>` }
=> name | OK | the tag's name is not seen outside its template, or in an untagged one
const <[CURSOR]x: string = "Hi";
function f() -> string { x + `<${x}>` + hello`<${1}>` }
=> x | OK | a lambda's parameter default, which is an error already
function f() -> int { let <[CURSOR]seed = 1; let g = (x: int = seed) -> int { x }; g() }
=> g | OK | an error that was already there does not matter
function <[CURSOR]f() -> int { "no" }"#,
        );
    }

    /// A workspace `implements` block can fill a STDLIB interface's slot,
    /// and the slot's declaration is then read-only source. Refusing the
    /// whole edit is the only answer: rewriting the override alone leaves
    /// `UnknownInterfaceMember`, and rewriting the interface is not ours to
    /// do. Checking only the cursor's own declaration would have missed
    /// this, because the override under the cursor IS in the workspace.
    #[test]
    fn a_group_reaching_read_only_source_is_refused() {
        let test = CursorTest::new(
            r#"class Money {
    cents: int

    implements baml.ToString {
        function <[CURSOR]to_string(self) -> string throws never { "money" }
    }
}
"#,
        );
        let error = rename(&test.db, test.cursor.file, test.cursor.offset, "render")
            .expect_err("the interface's declaration is stdlib source");
        assert!(
            matches!(error, RenameError::NotInWorkspace { .. }),
            "got {error:?}"
        );
        assert!(prepare_rename(&test.db, test.cursor.file, test.cursor.offset).is_err());
    }

    #[test]
    fn the_standard_library_is_read_only() {
        let test = at("let a = Status.Active", "Status");
        // A workspace symbol is fine; a stdlib one is not.
        assert!(rename(&test.db, test.cursor.file, test.cursor.offset, "State").is_ok());

        let stdlib = CursorTest::new(
            "function f() -> int throws never {\n    let d = baml.time.Dur<[CURSOR]ation;\n    0\n}\n",
        );
        let error = rename(&stdlib.db, stdlib.cursor.file, stdlib.cursor.offset, "Span")
            .expect_err("stdlib sources are read-only");
        assert!(
            matches!(error, RenameError::NotInWorkspace { .. }),
            "got {error:?}"
        );
    }

    #[test]
    fn the_replacement_must_be_one_identifier() {
        let test = at("enum Status", "Status");
        // `type` is a contextual keyword, a name a declaration may have.
        for bad in ["", "2legit", "has space", "with.dot", "with-dash", "class"] {
            let error = rename(&test.db, test.cursor.file, test.cursor.offset, bad)
                .expect_err("`{bad}` is not an identifier");
            assert_eq!(
                error,
                RenameError::InvalidName {
                    name: bad.to_string()
                },
                "renaming to {bad:?}"
            );
        }
    }

    #[test]
    fn prepare_rename_returns_the_token_under_the_cursor() {
        let test = at("let a = Status.Active", "Status");
        let range = prepare_rename(&test.db, test.cursor.file, test.cursor.offset)
            .expect("a use site is renameable");
        let text = test.cursor.file.text(&test.db);
        assert_eq!(&text[range.range], "Status");
    }

    #[test]
    fn a_position_that_names_nothing_is_refused() {
        let test = CursorTest::new("function f() -> int throws never {\n    <[CURSOR]42\n}\n");
        assert_eq!(
            prepare_rename(&test.db, test.cursor.file, test.cursor.offset),
            Err(RenameError::NotASymbol)
        );
    }

    /// Without this, an edit typed during a rename waits for the whole check.
    #[test]
    fn checking_a_copy_stops_when_the_request_is_cancelled() {
        let live = at("Status {", "Status").db;
        let (mut copy, _) = live.with_edits(|_| None);
        live.cancellation_token().cancel();
        // Runs until it is cancelled, or for ten seconds if it never is.
        let work = |copy: &ProjectDatabase| {
            for _ in 0..1000 {
                copy.unwind_if_revision_cancelled();
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        let checked = Cancelled::catch(AssertUnwindSafe(|| on_copy(&live, &mut copy, work)));
        assert!(matches!(checked, Err(Cancelled::Local)));
    }
}
