//! A program from its packages: every package lowered to `.bmeta` + `.bcu`
//! and linked into a [`baml_mir_linker::LinkedMirProgram`].

use std::collections::HashMap;

use baml_base::{FileId, Name, SourceRoot};
use baml_bcu::{BcuMeta, BcuModule};
use baml_compiler_diagnostics::{Diagnostic, Severity};
use baml_compiler2_hir::package::{edge_table, world_files, world_roots};
use baml_compiler2_hir_ty::{
    package_interface::{export_interface_ref, rust_interface_digest},
    render::Viewpoint,
};
use baml_compiler2_mir::OptLevel;
use baml_mir_linker::{MirLinkError, MirPackageInput, PackageEdge, PackageIdx};
use baml_type::wire::Digest;

use crate::{
    ProjectDatabase,
    check::ProjectDiagnostics,
    outside::{home_of, outside_suffix},
};

/// Errors that can occur during MIR lowering of a package.
#[derive(Debug)]
pub enum LoweringError {
    /// An internal invariant was violated during lowering (a compiler bug),
    /// carrying a diagnostic message.
    Internal(String),
}

impl std::fmt::Display for LoweringError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Internal(msg) => write!(f, "internal lowering error: {msg}"),
        }
    }
}

impl std::error::Error for LoweringError {}

fn build_line_starts(source: &str) -> Vec<u32> {
    let mut starts = vec![0u32];
    for (i, b) in source.bytes().enumerate() {
        if b == b'\n' {
            starts.push(u32::try_from(i + 1).unwrap_or(u32::MAX));
        }
    }
    starts
}

fn package_lowering_error(
    db: &dyn baml_compiler2_mir::Db,
    root: SourceRoot,
    error: &baml_compiler2_mir::MirInternalError,
) -> LoweringError {
    let at = error
        .span
        .and_then(|span| {
            let file = root
                .files(db)
                .iter()
                .copied()
                .find(|f| f.file_id(db) == span.file_id)?;
            let path = baml_compiler2_hir::file_package::artifact_source_path(db, file);
            let line_starts = build_line_starts(file.written_text(db));
            let at = file.written_range(db, span.range).start();
            let line = line_starts.partition_point(|&start| start <= u32::from(at));
            Some(format!("{path}:{line}"))
        })
        .unwrap_or_else(|| baml_compiler2_hir::package::package_label(db, root));
    LoweringError::Internal(format!("lowering package ({at}): {error}"))
}

/// A world - `root` with its dependency closure - that type-checked clean at
/// the database's current revision: this crate's only road to emit (the
/// emitter's own entry points are its lower layer, and code generation
/// probes what it lowers in debug builds). Holding the database by shared
/// reference, it cannot outlive an edit, so the program it compiles is the
/// program it checked.
///
/// The error predicate lives here and nowhere else: an error diagnostic
/// counts when its primary span is in a world file **or when it has no
/// span at all** - a span-less error is still an error of this check, and
/// gating on spans alone let it through. A refused world hands its errors
/// back ([`WorldHasErrors`]), so a caller renders this verdict instead of
/// re-deciding it.
#[must_use]
pub struct CheckedWorld<'db> {
    db: &'db ProjectDatabase,
    root: SourceRoot,
}

/// A [`CheckedWorld`] that can go to another thread, where it gets a clone of
/// the database it was checked in.
#[derive(Debug, Clone, Copy)]
pub struct CheckedRoot(SourceRoot);

impl CheckedRoot {
    /// The world again, in `db`. `db` has to be a clone of the database that
    /// it was checked in, with no change since.
    pub fn in_db(self, db: &ProjectDatabase) -> CheckedWorld<'_> {
        CheckedWorld { db, root: self.0 }
    }
}

impl std::fmt::Debug for CheckedWorld<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CheckedWorld")
            .field("root", &self.root)
            .finish_non_exhaustive()
    }
}

impl<'db> CheckedWorld<'db> {
    /// Admits `root`'s world when `diagnostics`, collected from the database
    /// at this revision, carry no error of it.
    ///
    /// # Errors
    ///
    /// [`WorldHasErrors`] with the world's error diagnostics.
    pub fn check(
        diagnostics: &ProjectDiagnostics<'db>,
        root: SourceRoot,
    ) -> Result<Self, WorldHasErrors> {
        let db = diagnostics.db();
        let world: std::collections::HashSet<FileId> = world_files(db, root)
            .iter()
            .map(|file| file.file_id(db))
            .collect();
        let errors: Vec<Diagnostic> = diagnostics
            .iter()
            .filter(|diagnostic| diagnostic.severity == Severity::Error)
            .filter(|diagnostic| {
                diagnostic
                    .primary_span()
                    .is_none_or(|span| world.contains(&span.file_id))
            })
            .cloned()
            .collect();
        if !errors.is_empty() {
            return Err(WorldHasErrors { errors });
        }
        Ok(Self { db, root })
    }

    /// [`Self::check`] over freshly collected diagnostics.
    ///
    /// # Errors
    ///
    /// As [`Self::check`].
    pub fn collect(db: &'db ProjectDatabase, root: SourceRoot) -> Result<Self, WorldHasErrors> {
        Self::check(&ProjectDiagnostics::collect(db), root)
    }

    /// This world without its database, to use on another thread with
    /// [`CheckedRoot::in_db`].
    #[must_use]
    pub fn detach(&self) -> CheckedRoot {
        CheckedRoot(self.root)
    }

    /// Compile the world through the pure `.bmeta` + O0 `.bcu` →
    /// `baml_mir_linker` pipeline, returning the linked and optimized
    /// [`baml_mir_linker::LinkedMirProgram`] prior to backend code emission.
    ///
    /// # Errors
    ///
    /// [`CompileProgramError`]: a package that fails to lower, a served
    /// package with no source, or a MIR link failure.
    pub fn compile_linked_mir(
        &self,
        opt: OptLevel,
    ) -> Result<baml_mir_linker::LinkedMirProgram, CompileProgramError> {
        compile_program_linked_mir(self.db, self.root, opt)
    }

    /// The world's packages as [`Self::compile_linked_mir`] links them, each
    /// with its `.bmeta` and `.bcu` encoded to artifact bytes; link them with
    /// [`SerializedProgram::decode_and_link`].
    ///
    /// # Errors
    ///
    /// [`CompileProgramError`]: a package that fails to lower or encode, or a
    /// served package with no source.
    pub fn serialize(&self) -> Result<SerializedProgram, CompileProgramError> {
        program_packages(self.db, self.root, |_, meta, module| {
            Ok(SerializedArtifacts {
                bmeta: meta.encode_artifact()?,
                bcu: module.encode_artifact()?,
            })
        })
    }

    /// The root package's interface as an artifact carries it.
    pub fn export_interface(&self) -> baml_compiler2_hir_ty::package_interface::BcuMeta {
        baml_compiler2_hir_ty::package_interface::export_interface(self.db, self.root)
    }
}

/// Why [`CheckedWorld::check`] refused a world: its error diagnostics.
#[derive(Debug)]
pub struct WorldHasErrors {
    errors: Vec<Diagnostic>,
}

impl WorldHasErrors {
    /// The world's error diagnostics, in the collector's order. Never empty:
    /// a world is refused only for an error.
    pub fn errors(&self) -> &[Diagnostic] {
        &self.errors
    }

    /// One line a build status can show: the first error with where it is,
    /// and how many more there are. A surface without a diagnostics list
    /// for the world's other files (a playground showing its root's files)
    /// otherwise has nothing to point the user at.
    pub fn summary(&self, db: &ProjectDatabase) -> String {
        let (first, rest) = self
            .errors
            .split_first()
            .unwrap_or_else(|| unreachable!("a world is refused only for an error"));
        let mut sources = std::collections::HashMap::new();
        let mut file_paths = std::collections::HashMap::new();
        if let Some(span) = first.primary_span()
            && let Some(path) = db.file_id_to_path(span.file_id)
        {
            if let Some(file) = db.get_file(path) {
                sources.insert(span.file_id, file.written_text(db).to_string());
            }
            file_paths.insert(span.file_id, path.clone());
        }
        let line = baml_compiler_diagnostics::render_diagnostic(
            first,
            &sources,
            &file_paths,
            &baml_compiler_diagnostics::RenderConfig::concise(),
        );
        match rest.len() {
            0 => line,
            1 => format!("{line} (and 1 more error)"),
            more => format!("{line} (and {more} more errors)"),
        }
    }
}

impl std::fmt::Display for WorldHasErrors {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let count = self.errors.len();
        write!(
            f,
            "the program has {count} compilation error{}",
            if count == 1 { "" } else { "s" }
        )
    }
}

impl std::error::Error for WorldHasErrors {}

/// Why a program could not be built.
#[derive(Debug)]
pub enum CompileProgramError {
    /// The world did not check clean, so nothing was emitted.
    WorldHasErrors(WorldHasErrors),
    /// A package failed to lower.
    Emit(LoweringError),
    /// The `.bcu` MIR modules failed to link.
    MirLink(MirLinkError),
    /// A package's `.bmeta` or `.bcu` artifact failed to encode or decode.
    Artifact(baml_artifact::Error),
    /// A package served from its interface — one with no source to emit —
    /// has no compiled output in the store, so nothing can stand in the
    /// program for it.
    ServedWithoutOutput { package: Name },
}

impl CompileProgramError {
    /// The message a build status shows: a refused world's first error and
    /// where it is (see [`WorldHasErrors::summary`]), any other failure as
    /// it displays.
    pub fn describe(&self, db: &ProjectDatabase) -> String {
        match self {
            Self::WorldHasErrors(refused) => refused.summary(db),
            Self::Emit(_)
            | Self::MirLink(_)
            | Self::Artifact(_)
            | Self::ServedWithoutOutput { .. } => self.to_string(),
        }
    }
}

impl std::fmt::Display for CompileProgramError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::WorldHasErrors(error) => write!(f, "{error}"),
            Self::Emit(error) => write!(f, "{error}"),
            Self::MirLink(error) => write!(f, "{error}"),
            Self::Artifact(error) => write!(f, "{error}"),
            Self::ServedWithoutOutput { package } => write!(
                f,
                "package `{package}` is served from its interface, but no store holds its \
                 compiled output"
            ),
        }
    }
}

impl std::error::Error for CompileProgramError {}

impl From<WorldHasErrors> for CompileProgramError {
    fn from(error: WorldHasErrors) -> Self {
        Self::WorldHasErrors(error)
    }
}

impl From<LoweringError> for CompileProgramError {
    fn from(error: LoweringError) -> Self {
        Self::Emit(error)
    }
}

impl From<MirLinkError> for CompileProgramError {
    fn from(error: MirLinkError) -> Self {
        Self::MirLink(error)
    }
}

impl From<baml_artifact::Error> for CompileProgramError {
    fn from(error: baml_artifact::Error) -> Self {
        Self::Artifact(error)
    }
}

/// One package of a program, in program order: the identity and edges the
/// linker binds it through, beside its artifacts.
pub struct ProgramPackage<A> {
    pub display_name: Name,
    pub kind: baml_mir_linker::PackageKind,
    pub edges: Vec<PackageEdge>,
    /// From [`outside_suffix`].
    pub symbol_suffix: Option<String>,
    /// From [`rust_interface_digest`].
    pub rust_digest: Digest,
    pub artifacts: A,
}

/// A world's packages in program order, and the position of its root.
pub struct ProgramPackages<A> {
    pub packages: Vec<ProgramPackage<A>>,
    pub root: PackageIdx,
}

/// A package's `.bmeta` and `.bcu` artifact bytes.
pub struct SerializedArtifacts {
    pub bmeta: Vec<u8>,
    pub bcu: Vec<u8>,
}

/// A world as [`CheckedWorld::serialize`] writes it: everything the linker
/// reads, free of the database.
pub type SerializedProgram = ProgramPackages<SerializedArtifacts>;

impl<A> ProgramPackages<A> {
    /// Links the packages, `artifacts` giving each one's `.bmeta` and `.bcu`
    /// in order, and optimizes the program in place at `opt`
    /// ([`baml_mir_linker::optimize_with_options`] with `hotswap`).
    fn link<'a>(
        &'a self,
        artifacts: impl IntoIterator<Item = (&'a BcuMeta, &'a BcuModule)>,
        opt: OptLevel,
        hotswap: bool,
    ) -> Result<baml_mir_linker::LinkedMirProgram, CompileProgramError> {
        let inputs: Vec<MirPackageInput<'_>> = self
            .packages
            .iter()
            .zip(artifacts)
            .map(|(package, (meta, module))| MirPackageInput {
                display_name: package.display_name.clone(),
                kind: package.kind,
                edges: package.edges.clone(),
                symbol_suffix: package.symbol_suffix.clone(),
                rust_digest: package.rust_digest,
                meta,
                module,
            })
            .collect();
        let mut linked = baml_mir_linker::link(&inputs, self.root)?;
        baml_mir_linker::optimize_with_options(&mut linked, opt, hotswap);
        Ok(linked)
    }
}

impl SerializedProgram {
    /// Decodes every package's artifacts, then links and optimizes them as
    /// [`CheckedWorld::compile_linked_mir`] does, with `hotswap` given here.
    ///
    /// # Errors
    ///
    /// [`CompileProgramError`]: artifacts that fail to decode, or a MIR link
    /// failure.
    pub fn decode_and_link(
        &self,
        opt: OptLevel,
        hotswap: bool,
    ) -> Result<baml_mir_linker::LinkedMirProgram, CompileProgramError> {
        let decoded = self
            .packages
            .iter()
            .map(|package| {
                Ok((
                    BcuMeta::decode_artifact(&package.artifacts.bmeta)?,
                    BcuModule::decode_artifact(&package.artifacts.bcu)?,
                ))
            })
            .collect::<Result<Vec<_>, baml_artifact::Error>>()?;
        self.link(
            decoded.iter().map(|(meta, module)| (meta, module)),
            opt,
            hotswap,
        )
    }
}

/// Compile `root`'s world through the pure per-package O0 `.bmeta` + `.bcu` →
/// `baml_mir_linker::link` + `baml_mir_linker::optimize` pipeline.
fn compile_program_linked_mir(
    db: &ProjectDatabase,
    root: SourceRoot,
    opt: OptLevel,
) -> Result<baml_mir_linker::LinkedMirProgram, CompileProgramError> {
    let lang = baml_compiler2_hir::package::lang_roots(db);
    let program = program_packages(db, root, |package, meta, module| {
        debug_assert!(
            lang.package_of(package).is_some()
                || package.kind(db) != baml_base::SourceRootKind::Stdlib,
            "a stdlib root is installed as a language package"
        );
        Ok((meta, module))
    })?;
    program.link(
        program.packages.iter().map(|package| package.artifacts),
        opt,
        baml_compiler2_mir::Db::compiler_flags(db).hot_swap,
    )
}

/// The packages of `root`'s world that a program of it holds, in program order.
pub(crate) fn program_roots(
    db: &ProjectDatabase,
    root: SourceRoot,
) -> Result<Vec<SourceRoot>, CompileProgramError> {
    let mut roots = Vec::new();
    for &package in world_roots(db, root) {
        if package != root && package.files(db).is_empty() {
            if package.interface(db).is_some() {
                return Err(CompileProgramError::ServedWithoutOutput {
                    package: Viewpoint::user_facing(db, root).display_label(package),
                });
            }
            continue;
        }
        roots.push(package);
    }
    Ok(baml_compiler2_hir::package::program_order(db, root, &roots))
}

/// `root`'s world in program order, `artifacts` turning each package's root,
/// interface (`.bmeta` shape) and O0 module (`.bcu` shape) into its
/// artifacts.
fn program_packages<'db, A>(
    db: &'db ProjectDatabase,
    root: SourceRoot,
    mut artifacts: impl FnMut(
        SourceRoot,
        &'db BcuMeta,
        &'db BcuModule,
    ) -> Result<A, CompileProgramError>,
) -> Result<ProgramPackages<A>, CompileProgramError> {
    let viewpoint = Viewpoint::user_facing(db, root);
    let ordered_roots = program_roots(db, root)?;
    let lang = baml_compiler2_hir::package::lang_roots(db);
    let positions: HashMap<SourceRoot, PackageIdx> = ordered_roots
        .iter()
        .enumerate()
        .map(|(idx, &package)| {
            (
                package,
                PackageIdx::new(u32::try_from(idx).expect("package count fits u32")),
            )
        })
        .collect();

    let home = home_of(db, root);
    let packages = ordered_roots
        .iter()
        .map(|&package| {
            let meta = export_interface_ref(db, package);
            let module = baml_compiler2_mir::lower_package_local(db, package, OptLevel::Zero)
                .as_deref()
                .map_err(|err| {
                    CompileProgramError::Emit(package_lowering_error(db, package, err))
                })?;
            Ok(ProgramPackage {
                artifacts: artifacts(package, meta, module)?,
                display_name: viewpoint.display_label(package),
                kind: lang.package_of(package).map_or(
                    baml_mir_linker::PackageKind::Ordinary,
                    baml_mir_linker::PackageKind::Language,
                ),
                edges: edge_table(db, package)
                    .iter()
                    .filter_map(|(name, target)| {
                        Some(PackageEdge {
                            name: name.clone(),
                            target: positions.get(target).copied()?,
                        })
                    })
                    .collect(),
                symbol_suffix: outside_suffix(db, &home, package),
                // The symbols of a language package have its fixed name.
                rust_digest: match lang.package_of(package) {
                    Some(_) => Digest::default(),
                    None => rust_interface_digest(db, package),
                },
            })
        })
        .collect::<Result<_, CompileProgramError>>()?;

    Ok(ProgramPackages {
        packages,
        root: positions
            .get(&root)
            .copied()
            .unwrap_or_else(|| unreachable!("the root is always in the program")),
    })
}

/// Each package of `root`'s world in program order, carrying only its `.bmeta`
/// ([`BcuMeta`]). No MIR/BCU lowering is performed, and packages served solely
/// from an interface are included directly.
pub fn program_meta_packages(db: &ProjectDatabase, root: SourceRoot) -> ProgramPackages<&BcuMeta> {
    let viewpoint = Viewpoint::user_facing(db, root);
    let mut raw_roots = Vec::new();
    for &package in world_roots(db, root) {
        if package != root && package.files(db).is_empty() && package.interface(db).is_none() {
            continue;
        }
        raw_roots.push(package);
    }

    let ordered_roots = baml_compiler2_hir::package::program_order(db, root, &raw_roots);
    let lang = baml_compiler2_hir::package::lang_roots(db);
    let positions: HashMap<SourceRoot, PackageIdx> = ordered_roots
        .iter()
        .enumerate()
        .map(|(idx, &package)| {
            (
                package,
                PackageIdx::new(u32::try_from(idx).expect("package count fits u32")),
            )
        })
        .collect();

    let home = home_of(db, root);
    let packages = ordered_roots
        .iter()
        .map(|&package| {
            let meta = export_interface_ref(db, package);
            ProgramPackage {
                artifacts: meta,
                display_name: viewpoint.display_label(package),
                kind: lang.package_of(package).map_or(
                    baml_mir_linker::PackageKind::Ordinary,
                    baml_mir_linker::PackageKind::Language,
                ),
                edges: edge_table(db, package)
                    .iter()
                    .filter_map(|(name, target)| {
                        Some(PackageEdge {
                            name: name.clone(),
                            target: positions.get(target).copied()?,
                        })
                    })
                    .collect(),
                symbol_suffix: outside_suffix(db, &home, package),
                rust_digest: match lang.package_of(package) {
                    Some(_) => Digest::default(),
                    None => rust_interface_digest(db, package),
                },
            }
        })
        .collect();

    ProgramPackages {
        packages,
        root: positions
            .get(&root)
            .copied()
            .unwrap_or_else(|| unreachable!("the root is always in the program")),
    }
}

#[cfg(test)]
mod tests {
    use baml_base::SourceRootKind;
    use baml_compiler_diagnostics::DiagnosticId;

    use super::*;
    use crate::SourceRootSpec;

    fn clean_world_db() -> (ProjectDatabase, SourceRoot) {
        let mut db = ProjectDatabase::new();
        let root = db
            .add_source_root(SourceRootSpec::new(".", SourceRootKind::Workspace))
            .unwrap_or_else(|err| unreachable!("a fresh database has no workspace root: {err}"));
        db.add_or_update_file_in(
            root,
            std::path::Path::new("main.baml"),
            "function f() -> int { 0 }",
        )
        .unwrap();
        (db, root)
    }

    #[test]
    fn a_package_outside_the_project_has_symbols_of_its_own() {
        let files = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(files.path().join("home/packages/auth")).unwrap();
        std::fs::create_dir_all(files.path().join("theirs/auth")).unwrap();
        std::fs::write(files.path().join("home/baml.workspace.toml"), "").unwrap();
        let mut db = ProjectDatabase::new();
        db.ensure_stdlib_sources();
        let mut add = |path: &str, kind, code: &str| {
            let dir = files.path().join(path);
            let root = db.add_source_root(SourceRootSpec::new(&dir, kind)).unwrap();
            db.add_or_update_file_in(root, &dir.join("main.baml"), code)
                .unwrap();
            root
        };
        let app = add(
            "home/apps/app",
            SourceRootKind::Workspace,
            "function main() -> string { ours.which() + theirs.which() }",
        );
        let which = "rust function which() -> string";
        let ours = add("home/packages/auth", SourceRootKind::Dependency, which);
        let theirs = add("theirs/auth", SourceRootKind::Dependency, which);
        for (name, root) in [("ours", ours), ("theirs", theirs)] {
            let name = Name::new(name);
            db.add_dependency(app, baml_base::Dependency { name, root })
                .unwrap();
        }

        let linked = compile_program_linked_mir(&db, app, OptLevel::Zero).unwrap();
        let package = |name: &str| {
            let found = linked.packages.iter().find(|p| p.display_name == *name);
            found.unwrap_or_else(|| panic!("no package `{name}`"))
        };
        assert_eq!(package("ours").meta_digest, package("theirs").meta_digest);
        assert_eq!(package("ours").symbol_suffix, None);
        let home = home_of(&db, app);
        let suffix = outside_suffix(&db, &home, theirs);
        assert_eq!(suffix.as_ref().map(String::len), Some(16));
        assert_eq!(package("theirs").symbol_suffix, suffix);
    }

    #[test]
    fn rust_symbols_change_with_the_interface_but_not_with_tests() {
        let mut db = ProjectDatabase::new();
        db.ensure_stdlib_sources();
        let mut add = |path: &str, kind| {
            let dir = std::path::Path::new(path);
            db.add_source_root(SourceRootSpec::new(dir, kind)).unwrap()
        };
        let dep = add("/dep", SourceRootKind::Workspace);
        let app = add("/app", SourceRootKind::Workspace);
        db.add_dependency(
            app,
            baml_base::Dependency {
                name: Name::new("dep"),
                root: dep,
            },
        )
        .unwrap();
        let write = |db: &mut ProjectDatabase, path: &str, code: &str| {
            let root = if path.starts_with("/dep") { dep } else { app };
            db.add_or_update_file_in(root, std::path::Path::new(path), code)
                .unwrap();
        };
        let dep_code = "class Key { id: int }";
        let app_code = "class Box { size: int }\n\
                        rust function open(box: Box, key: dep.Key) -> string";
        write(&mut db, "/dep/main.baml", dep_code);
        write(&mut db, "/app/main.baml", app_code);
        // `one/two/` comes before the file of `one/`.
        write(&mut db, "/app/one/z.baml", "function one() -> int { 1 }");
        write(
            &mut db,
            "/app/one/two/q.baml",
            "function two() -> int { 2 }",
        );
        let digests = |db: &ProjectDatabase| [dep, app].map(|root| rust_interface_digest(db, root));
        let before = digests(&db);
        let interface = baml_compiler2_hir_ty::package_interface::interface_digest(&db, app);

        // Tests of both packages: in a file of their own, and nested ones next
        // to other code.
        write(
            &mut db,
            "/dep/some.baml",
            "test \"a\" { assert.equal(1, 1) }",
        );
        let nested = "testset \"outer\" {
            testset \"inner\" {
                testset \"innermost\" {
                    for (let i in [1, 2]) {
                        test \"t\" + i.to_string() {
                            let same = (n: int) -> int { n };
                            assert.equal(same(i), i)
                        }
                    }
                }
                test \"next to it\" { assert.equal(1, 1) }
            }
        }";
        let with_test = format!("{app_code}\n{nested}");
        write(&mut db, "/app/main.baml", &with_test);
        let diagnostics = crate::ProjectDiagnostics::collect(&db);
        assert!(crate::CheckedWorld::check(&diagnostics, app).is_ok());
        assert_eq!(digests(&db), before);
        let driver = std::path::Path::new("/app/driver.baml");
        db.add_test_driver(app, driver, "function drive() -> int { 1 }")
            .unwrap();
        assert_eq!(digests(&db), before);
        // With these tests, `one/` is the first folder.
        write(
            &mut db,
            "/app/one/a.baml",
            "test \"e\" { assert.equal(1, 1) }",
        );
        assert_eq!(digests(&db), before);

        // A folder with only tests, and a driver in a folder of its own.
        write(
            &mut db,
            "/app/checks/some.baml",
            "test \"d\" { assert.equal(1, 1) }",
        );
        assert_eq!(digests(&db), before);
        let folder = std::path::Path::new("/app/runner/driver.baml");
        db.add_test_driver(app, folder, "function drive() -> int { 1 }")
            .unwrap();
        db.remove_file(driver);
        assert_eq!(digests(&db), before);
        // Code of the user at the path of a driver, after it or in its place.
        let code = "function drive() -> int { 1 }";
        write(&mut db, "/app/runner/driver.baml", code);
        assert_ne!(digests(&db), before);
        db.add_test_driver(app, folder, code).unwrap();
        assert_eq!(digests(&db), before);
        db.remove_file(folder);
        write(&mut db, "/app/runner/driver.baml", code);
        assert_ne!(digests(&db), before);
        db.add_test_driver(app, folder, code).unwrap();
        assert_eq!(digests(&db), before);
        // The digest of the whole interface still has them.
        assert_ne!(
            baml_compiler2_hir_ty::package_interface::interface_digest(&db, app),
            interface
        );

        // Everything else that Rust is compiled against.
        for (from, to) in [
            ("size: int", "size: string"),
            ("size: int", "size: int\n color: int"),
            ("box: Box", "box: Box?"),
            ("-> string", "-> int"),
            ("function open", "function shut"),
        ] {
            write(&mut db, "/app/main.baml", &with_test.replace(from, to));
            let [same, changed] = digests(&db);
            assert_eq!(same, before[0]);
            assert_ne!(changed, before[1], "{from} -> {to}");
        }
        write(&mut db, "/app/main.baml", &with_test);
        assert_eq!(digests(&db), before);
        write(&mut db, "/dep/main.baml", "class Key { id: string }");
        let [dep_digest, app_digest] = digests(&db);
        assert_ne!(dep_digest, before[0]);
        assert_ne!(app_digest, before[1], "a type of a dependency");
    }

    #[test]
    fn root_application_version_survives_artifacts_and_metadata_only_updates() {
        let mut db = ProjectDatabase::new();
        db.ensure_stdlib_sources();
        let root = db
            .add_source_root(SourceRootSpec::new(
                "/version-test",
                SourceRootKind::Workspace,
            ))
            .unwrap();
        db.add_or_update_file_in(
            root,
            std::path::Path::new("/version-test/main.baml"),
            "function f() -> int { 0 }",
        )
        .unwrap();
        for version in [None, Some("1.2.3+build.4"), Some("2.0.0-beta.1"), None] {
            db.set_package_claim(
                root,
                baml_base::PackageClaim {
                    version: version.map(str::to_owned),
                    ..Default::default()
                },
            );
            let serialized = CheckedWorld::collect(&db, root)
                .unwrap()
                .serialize()
                .unwrap();
            let linked = serialized.decode_and_link(OptLevel::Two, false).unwrap();
            assert_eq!(
                linked.packages[linked.root_package.as_usize()]
                    .claimed_version
                    .as_deref(),
                version
            );
        }
    }

    /// An error with no span belongs to no file, and still refuses the world.
    #[test]
    fn a_span_less_error_refuses_the_world() {
        let (db, root) = clean_world_db();
        let diagnostics = ProjectDiagnostics::from_parts_for_test(
            &db,
            vec![Diagnostic::error(DiagnosticId::TypeMismatch, "span-less")],
        );
        let refused = CheckedWorld::check(&diagnostics, root).expect_err("the error counts");
        assert_eq!(refused.errors().len(), 1);
    }

    /// The control: a span-less warning is no error.
    #[test]
    fn a_span_less_warning_admits_the_world() {
        let (db, root) = clean_world_db();
        let diagnostics = ProjectDiagnostics::from_parts_for_test(
            &db,
            vec![Diagnostic::warning(DiagnosticId::TypeMismatch, "span-less")],
        );
        assert!(CheckedWorld::check(&diagnostics, root).is_ok());
    }
}
