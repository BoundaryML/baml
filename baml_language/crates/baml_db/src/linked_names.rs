//! What the ids of a [`LinkedMirProgram`] name in the database it was
//! compiled from, for tools that print or check linked MIR.
//!
//! Linking gives every package's own types, globals, functions and files one
//! run of the program's ids, in the order its unit has them. So an id is
//! answered by the unit of the package it falls in ([`BcuResolver`]), at its
//! place in that run.

use std::{collections::HashMap, ops::Range};

use baml_base::{SourceFile, SourceRoot, Span};
use baml_bcu::{BcuFileId, BcuSpan, FuncId, GlobalId, TypeDefId};
use baml_compiler2_hir::loc::FunctionLoc;
use baml_compiler2_hir_ty::extern_loc::GlobalRef;
use baml_compiler2_mir::{BcuLookup, BcuResolveError, BcuResolver, OptLevel, ResolvedFunc};
use baml_mir_linker::{LinkedMirProgram, PackageIdx};
use baml_type::DeclName;

use crate::{ProjectDatabase, program::program_roots};

/// The names of a linked program's ids.
pub struct LinkedNames<'a, 'db> {
    db: &'db ProjectDatabase,
    program: &'a LinkedMirProgram,
    /// Each package of the program, by [`PackageIdx`].
    packages: Vec<BcuResolver<'db, 'db>>,
    positions: HashMap<SourceRoot, PackageIdx>,
}

impl<'a, 'db> LinkedNames<'a, 'db> {
    /// The names of `program`, which [`crate::CheckedWorld::compile_linked_mir`]
    /// made of `root`'s world in `db`.
    ///
    /// # Errors
    ///
    /// [`BcuResolveError`]: a package's unit names a dependency `db` does not
    /// have, so `program` is not of this world.
    ///
    /// # Panics
    ///
    /// When `program` was not made of `root`'s world.
    pub fn new(
        db: &'db ProjectDatabase,
        root: SourceRoot,
        program: &'a LinkedMirProgram,
    ) -> Result<Self, BcuResolveError> {
        let roots = program_roots(db, root)
            .unwrap_or_else(|error| panic!("the program was compiled from this world: {error}"));
        assert_eq!(
            roots.len(),
            program.packages.len(),
            "the program was compiled from this world"
        );
        let positions = roots
            .iter()
            .zip(&program.packages)
            .map(|(&root, package)| (root, package.idx))
            .collect();
        let packages = roots
            .iter()
            .map(|&package| {
                let unit = baml_compiler2_mir::lower_package_local(db, package, OptLevel::Zero)
                    .as_deref()
                    .unwrap_or_else(|error| panic!("the program was linked from it: {error}"));
                BcuResolver::new(db, package, unit)
            })
            .collect::<Result<_, _>>()?;
        Ok(Self {
            db,
            program,
            packages,
            positions,
        })
    }

    /// Where the program holds `root`'s package, if it does.
    pub fn package_of(&self, root: SourceRoot) -> Option<PackageIdx> {
        self.positions.get(&root).copied()
    }

    /// Where the program holds a declared function, `None` if it owns no slot
    /// (see [`baml_compiler2_mir::func_id_for_function`]).
    pub fn func_id(&self, function: FunctionLoc<'db>) -> Option<FuncId> {
        let root = function.file(self.db).source_root(self.db);
        let range = &self.program.package(self.package_of(root)?).func_range;
        let id = baml_compiler2_mir::func_id_for_function(self.db, root, function)?;
        Some(FuncId::new(range.start + id.raw()))
    }

    /// The names as code of `package` reads them.
    pub fn in_package(&self, package: PackageIdx) -> LinkedLookup<'_, 'a, 'db> {
        LinkedLookup {
            names: self,
            package,
        }
    }

    fn unit(&self, package: PackageIdx) -> &BcuResolver<'db, 'db> {
        &self.packages[package.as_usize()]
    }
}

/// `id`'s place in `range`, the run of ids its package has.
fn local(id: u32, range: &Range<u32>) -> u32 {
    id - range.start
}

/// [`LinkedNames`] for the code of one package of the program.
#[derive(Clone, Copy)]
pub struct LinkedLookup<'n, 'a, 'db> {
    names: &'n LinkedNames<'a, 'db>,
    package: PackageIdx,
}

impl<'db> BcuLookup<'db> for LinkedLookup<'_, '_, 'db> {
    fn db(&self) -> &'db dyn baml_compiler2_mir::Db {
        self.names.db
    }

    fn root(&self) -> SourceRoot {
        self.names.unit(self.package).root()
    }

    fn resolve_type_def(&self, id: TypeDefId) -> Option<DeclName> {
        let program = self.names.program;
        let (package, _) = program.type_defs.get(id.as_usize())?;
        let range = &program.package(*package).type_def_range;
        self.names
            .unit(*package)
            .resolve_type_def(TypeDefId::new(local(id.raw(), range)))
    }

    fn find_type_def(&self, decl: &DeclName) -> Option<TypeDefId> {
        let package = self.names.package_of(decl.root())?;
        let id = self.names.unit(package).find_type_def(decl)?;
        let range = &self.names.program.package(package).type_def_range;
        Some(TypeDefId::new(range.start + id.raw()))
    }

    fn resolve_global_name(&self, id: GlobalId) -> Option<DeclName> {
        let program = self.names.program;
        let (package, _) = program.globals.get(id.as_usize())?;
        let range = &program.package(*package).global_range;
        self.names
            .unit(*package)
            .resolve_global_name(GlobalId::new(local(id.raw(), range)))
    }

    fn resolve_global(&self, id: GlobalId) -> Option<GlobalRef<'db>> {
        let program = self.names.program;
        let (package, _) = program.globals.get(id.as_usize())?;
        let range = &program.package(*package).global_range;
        self.names
            .unit(*package)
            .resolve_global(GlobalId::new(local(id.raw(), range)))
    }

    fn resolve_func(&self, id: FuncId) -> Option<ResolvedFunc<'db>> {
        let program = self.names.program;
        let (package, _) = program.funcs.get(id.as_usize())?;
        let linked = program.package(*package);
        let resolved = self
            .names
            .unit(*package)
            .resolve_func(FuncId::new(local(id.raw(), &linked.func_range)))?;
        Some(match resolved {
            // The one answer that holds an id of its package's unit.
            ResolvedFunc::TagThunk {
                root,
                owner,
                member,
                index,
            } => ResolvedFunc::TagThunk {
                root,
                owner: TypeDefId::new(linked.type_def_range.start + owner.raw()),
                member,
                index,
            },
            ResolvedFunc::Function(_)
            | ResolvedFunc::GlobalInit(_)
            | ResolvedFunc::PackageInit(_)
            | ResolvedFunc::TestInit(_)
            | ResolvedFunc::FunctionTagThunk { .. }
            | ResolvedFunc::OpaqueImport => resolved,
        })
    }

    fn resolve_file(&self, file: BcuFileId) -> Option<SourceFile> {
        // Not by `LinkedFile::package`: a unit's files can be another
        // package's, copied in with an `inline` function.
        let package = self
            .names
            .program
            .packages
            .iter()
            .find(|package| package.file_range.contains(&file.raw()))?;
        self.names
            .unit(package.idx)
            .resolve_file(BcuFileId::new(local(file.raw(), &package.file_range)))
    }

    fn resolve_span(&self, span: BcuSpan) -> Option<Span> {
        let file = self.resolve_file(span.file)?;
        Some(Span::new(
            file.file_id(self.names.db),
            text_size::TextRange::new(span.start.into(), span.end.into()),
        ))
    }
}
