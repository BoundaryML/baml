//! The front end and MIR link of one runtime compile.

use std::{
    collections::{HashMap, HashSet},
    ops::Range,
    path::PathBuf,
};

use baml_bcu::{BcuMeta, BcuModule, FuncId, mir::OptLevel};
use baml_db::{
    CheckedWorld, Dependency, LangPackage, Name, ProjectDatabase, ProjectDiagnostics, SourceRoot,
    SourceRootKind, SourceRootSpec,
};
use baml_mir_linker::{LinkedMirProgram, MirPackageInput, PackageEdge, PackageIdx, PackageKind};
use borsh::{BorshDeserialize, BorshSerialize};

use crate::{
    diagnostic::{Diagnostic, owned_diagnostic},
    ids::{IdExtent, IdMap, IdMapError, IdRanges, RuntimeBases},
    image::{HostImage, index_u32},
};

/// Virtual root the submitted files are placed under.
pub(crate) const RUNTIME_VIRTUAL_ROOT: &str = "<runtime>";
/// Virtual root of the mounted packages' source roots.
const MOUNT_VIRTUAL_ROOT: &str = "<builtin>/mounts";
/// Display name of the new package when the request names none.
const DEFAULT_DISPLAY_NAME: &str = "runtime";

/// A package a compile can mount: one of the host image's packages, by its
/// index in [`HostImage::packages`], or a dynamic package compiled earlier,
/// by the id the caller gave it in [`CompileRequest::dynamic_packages`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub enum PackageRef {
    Host(u32),
    Dynamic(u32),
}

/// A package compiled at run time by an earlier [`compile`], as a later
/// compile mounts it. [`CompiledPackage::to_dynamic_package`] produces it.
#[derive(Clone, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct DynamicPackage {
    /// The caller's identity for the package. The runtime uses the package
    /// id it assigned when it loaded the package.
    pub id: u32,
    /// The package's display name.
    pub display_name: String,
    /// The package's interface artifact (`.bmeta`).
    pub interface: Vec<u8>,
    /// The package's compilation unit artifact (`.bcu`).
    pub bcu: Vec<u8>,
    /// The package's own aliases: the edges its compile mounted.
    pub edges: Vec<(String, PackageRef)>,
}

/// One `reflect.Package.compile` request.
#[derive(Clone, Debug, Default)]
pub struct CompileRequest {
    /// Package-relative paths and source text. A path under `ns_<name>/`
    /// directories places its declarations in namespace `<name>`, as in a
    /// project.
    pub files: Vec<(String, String)>,
    /// The packages the new source imports, each under its alias.
    pub packages: Vec<(String, PackageRef)>,
    /// Every dynamic package reachable from `packages` through mounts and
    /// edges. Packages the compile does not reach are ignored.
    pub dynamic_packages: Vec<DynamicPackage>,
    /// Display name of the new package (default `runtime`).
    pub display_name: Option<String>,
    /// Optimization level of the link (default: the host image's level).
    pub opt: Option<OptLevel>,
}

/// Where a package of a [`CompiledPackage::program`] comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PackageOrigin {
    /// A host package: its ids in the link are its ids in the running
    /// program.
    Host,
    /// A dynamic package loaded earlier, by [`DynamicPackage::id`]. Its
    /// declarations already exist in the running program at the ranges the
    /// runtime gave it when it was loaded.
    Dynamic(u32),
    /// The package this compile produced. Its declarations do not exist yet.
    New,
}

/// The output of one runtime compile.
#[derive(Clone, Debug)]
pub struct CompiledPackage {
    /// The new package's display name.
    pub display_name: String,
    /// The new package's interface artifact (`.bmeta`): what a later compile
    /// mounts and what `PackageObject.surface` holds.
    pub interface: Vec<u8>,
    /// The new package's compilation unit artifact (`.bcu`).
    pub bcu: Vec<u8>,
    /// The request's aliases, kept so the package can itself be mounted.
    pub edges: Vec<(String, PackageRef)>,
    /// The host packages, the dynamic packages the compile reached, and the
    /// new package, linked and optimized. Its root package is the new
    /// package.
    pub program: LinkedMirProgram,
    /// The new package's index in `program`.
    pub package: PackageIdx,
    /// The origin of each package of `program`, by index.
    pub origins: Vec<PackageOrigin>,
    /// How many ids of each kind the host's own link assigns.
    pub host_extent: IdExtent,
    /// Warnings and other non-error diagnostics.
    pub diagnostics: Vec<Diagnostic>,
}

impl CompiledPackage {
    /// The package as a later compile mounts it, under runtime id `id`.
    pub fn to_dynamic_package(&self, id: u32) -> DynamicPackage {
        DynamicPackage {
            id,
            display_name: self.display_name.clone(),
            interface: self.interface.clone(),
            bcu: self.bcu.clone(),
            edges: self.edges.clone(),
        }
    }

    /// The ids of `program` that belong to package `package`.
    pub fn ids_of(&self, package: PackageIdx) -> IdRanges {
        IdRanges::of(&self.program, package)
    }

    /// The ids the new package's declarations have in `program`. These are
    /// the declarations the running program does not have yet; the runtime
    /// reserves `type_defs.len()` type ids and `globals.len()` global slots
    /// for them.
    pub fn new_ids(&self) -> IdRanges {
        self.ids_of(self.package)
    }

    /// The new package's `$init` function in `program`, if it has one.
    pub fn init_func(&self) -> Option<FuncId> {
        self.program.package(self.package).init_func
    }

    /// The map from `program`'s ids to the running program's: host ids map to
    /// themselves, each dynamic package's ids to its placement in `dynamic`
    /// (by [`DynamicPackage::id`]), and the new package's to `new`.
    ///
    /// # Errors
    ///
    /// A dynamic package of the link without a placement, or a placement
    /// that overlaps the host's ids.
    pub fn id_map(
        &self,
        dynamic: &[(u32, RuntimeBases)],
        new: RuntimeBases,
    ) -> Result<IdMap, IdMapError> {
        let mut placements = Vec::new();
        for (index, origin) in self.origins.iter().enumerate() {
            let package = PackageIdx::new(index_u32(index));
            match origin {
                PackageOrigin::Host => {}
                PackageOrigin::Dynamic(id) => {
                    let bases = dynamic
                        .iter()
                        .find(|(placed, _)| placed == id)
                        .map(|(_, bases)| *bases)
                        .ok_or(IdMapError::MissingPlacement { id: *id })?;
                    placements.push((package, bases));
                }
                PackageOrigin::New => placements.push((package, new)),
            }
        }
        IdMap::new(&self.program, self.host_extent, &placements)
    }
}

/// Compile `request` against `image`.
///
/// On success the new package is type-checked, lowered, and linked after
/// the host packages and the dynamic packages it reaches. On failure every
/// diagnostic the compile produced is returned, errors and warnings alike.
///
/// A compiler panic is caught and reported as `E_RUNTIME_INTERNAL` on
/// targets that unwind. On `wasm32-unknown-unknown` a panic aborts the module;
/// the request checks below avoid every panic this crate can foresee.
///
/// # Errors
///
/// The compile's diagnostics, at least one of them an error.
pub fn compile(
    image: &HostImage,
    request: CompileRequest,
) -> Result<CompiledPackage, Vec<Diagnostic>> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        compile_inner(image, request)
    }))
    .unwrap_or_else(|payload| {
        let message = payload
            .downcast_ref::<&str>()
            .map(|text| (*text).to_owned())
            .or_else(|| payload.downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "the compiler panicked".to_owned());
        Err(vec![Diagnostic::error(
            "E_RUNTIME_INTERNAL",
            format!("internal compiler error: {message}"),
        )])
    })
}

/// A decoded dynamic package of the request.
struct Decoded {
    meta: BcuMeta,
    module: BcuModule,
}

/// A package the compile database mounts, in creation order.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Mount {
    Host(usize),
    Dynamic(usize),
}

fn request_error(message: impl Into<String>) -> Vec<Diagnostic> {
    vec![Diagnostic::error("E_RUNTIME_REQUEST", message)]
}

fn mount_error(message: impl Into<String>) -> Vec<Diagnostic> {
    vec![Diagnostic::error("E_RUNTIME_MOUNT", message)]
}

/// A submitted path as a compiler virtual path under [`RUNTIME_VIRTUAL_ROOT`],
/// slash-separated whatever the host OS.
fn runtime_source_virtual_path(path: &str) -> PathBuf {
    let path = path.replace('\\', "/");
    PathBuf::from(format!(
        "{RUNTIME_VIRTUAL_ROOT}/{}",
        path.trim_start_matches('/')
    ))
}

/// The edge every package has to language package `language`, which the
/// database adds to every root as part of the prelude.
fn is_prelude_edge(name: &Name, target_kind: PackageKind) -> bool {
    matches!(target_kind, PackageKind::Language(language) if name.as_str() == language.manifest_name())
}

#[allow(clippy::too_many_lines)]
fn compile_inner(
    image: &HostImage,
    request: CompileRequest,
) -> Result<CompiledPackage, Vec<Diagnostic>> {
    let CompileRequest {
        files,
        packages: aliases,
        dynamic_packages,
        display_name,
        opt,
    } = request;
    let display_name = display_name.unwrap_or_else(|| DEFAULT_DISPLAY_NAME.to_owned());
    let opt = opt.unwrap_or_else(|| image.opt_level());
    let host = image.packages();

    // 1. Index and decode the dynamic packages; check every reference.
    let mut dynamic_index: HashMap<u32, usize> = HashMap::new();
    for (index, package) in dynamic_packages.iter().enumerate() {
        if dynamic_index.insert(package.id, index).is_some() {
            return Err(request_error(format!(
                "dynamic package id {} is given twice",
                package.id
            )));
        }
    }
    let resolve = |reference: PackageRef| -> Result<Mount, Vec<Diagnostic>> {
        match reference {
            PackageRef::Host(index) if (index as usize) < host.len() => {
                Ok(Mount::Host(index as usize))
            }
            PackageRef::Host(index) => Err(request_error(format!(
                "host package {index} does not exist"
            ))),
            PackageRef::Dynamic(id) => dynamic_index
                .get(&id)
                .map(|&index| Mount::Dynamic(index))
                .ok_or_else(|| request_error(format!("dynamic package {id} was not supplied"))),
        }
    };
    let mut seen_aliases = HashSet::new();
    for (alias, _) in &aliases {
        if !seen_aliases.insert(alias.as_str()) {
            return Err(mount_error(format!("alias `{alias}` is given twice")));
        }
    }

    // 2. The mounts the compile reaches, and their edges.
    let mount_edges = |mount: Mount| -> Result<Vec<(Name, Mount)>, Vec<Diagnostic>> {
        match mount {
            Mount::Host(index) => Ok(host[index]
                .edges
                .iter()
                .map(|edge| (edge.name.clone(), Mount::Host(edge.target.as_usize())))
                .collect()),
            Mount::Dynamic(index) => dynamic_packages[index]
                .edges
                .iter()
                .map(|(name, target)| Ok((Name::new(name.as_str()), resolve(*target)?)))
                .collect(),
        }
    };
    let mount_kind = |mount: Mount| match mount {
        Mount::Host(index) => host[index].kind,
        Mount::Dynamic(_) => PackageKind::Ordinary,
    };
    let mut reached: Vec<Mount> = Vec::new();
    let mut queue: Vec<Mount> = aliases
        .iter()
        .map(|(_, target)| resolve(*target))
        .collect::<Result<_, _>>()?;
    while let Some(mount) = queue.pop() {
        if reached.contains(&mount) || matches!(mount_kind(mount), PackageKind::Language(_)) {
            continue;
        }
        reached.push(mount);
        queue.extend(mount_edges(mount)?.into_iter().map(|(_, target)| target));
    }
    // Creation order: every mount after the mounts its edges reach.
    let mut edges_of: HashMap<Mount, Vec<(Name, Mount)>> = HashMap::new();
    for &mount in &reached {
        edges_of.insert(mount, mount_edges(mount)?);
    }
    let mut ordered: Vec<Mount> = Vec::with_capacity(reached.len());
    while ordered.len() < reached.len() {
        let next = reached.iter().copied().find(|mount| {
            !ordered.contains(mount)
                && edges_of[mount].iter().all(|(_, target)| {
                    ordered.contains(target)
                        || matches!(mount_kind(*target), PackageKind::Language(_))
                })
        });
        match next {
            Some(mount) => ordered.push(mount),
            None => {
                return Err(mount_error(
                    "the mounted packages reach each other in a cycle",
                ));
            }
        }
    }
    let mut decoded: HashMap<usize, Decoded> = HashMap::new();
    for mount in &ordered {
        if let Mount::Dynamic(index) = *mount {
            let package = &dynamic_packages[index];
            let meta = BcuMeta::decode_artifact(&package.interface).map_err(|error| {
                mount_error(format!(
                    "cannot decode the interface of `{}`: {error}",
                    package.display_name
                ))
            })?;
            let module = BcuModule::decode_artifact(&package.bcu).map_err(|error| {
                mount_error(format!(
                    "cannot decode the compilation unit of `{}`: {error}",
                    package.display_name
                ))
            })?;
            decoded.insert(index, Decoded { meta, module });
        }
    }

    // 3. The compile database: the stdlib served from the image's
    // interfaces, one `Dynamic` root per mount served from its interface,
    // and the workspace root for the submitted files.
    let mut db = ProjectDatabase::new();
    db.ensure_precompiled_stdlib(image.stdlib_interfaces());
    let prelude: HashMap<Name, SourceRoot> = db
        .stdlib_prelude()
        .iter()
        .map(|dependency| (dependency.name.clone(), dependency.root))
        .collect();
    let root_of_language = |language: LangPackage| -> Result<SourceRoot, Vec<Diagnostic>> {
        prelude
            .get(&Name::new(language.manifest_name()))
            .copied()
            .ok_or_else(|| {
                mount_error(format!(
                    "standard-library package `{}` is not part of the prelude",
                    language.manifest_name()
                ))
            })
    };
    let workspace = db
        .add_source_root(SourceRootSpec::new(
            RUNTIME_VIRTUAL_ROOT,
            SourceRootKind::Workspace,
        ))
        .map_err(|error| mount_error(format!("cannot create the workspace root: {error}")))?;
    let mut roots: HashMap<Mount, SourceRoot> = HashMap::new();
    for (position, &mount) in ordered.iter().enumerate() {
        let (name, interface) = match mount {
            Mount::Host(index) => {
                let package = &host[index];
                let blob = package.meta.encode_artifact().map_err(|error| {
                    mount_error(format!(
                        "cannot encode the interface of `{}`: {error}",
                        package.display_name
                    ))
                })?;
                (package.display_name.clone(), blob)
            }
            Mount::Dynamic(index) => {
                let package = &dynamic_packages[index];
                (
                    Name::new(package.display_name.as_str()),
                    package.interface.clone(),
                )
            }
        };
        let mut dependencies = Vec::new();
        for (edge, target) in &edges_of[&mount] {
            let target_kind = mount_kind(*target);
            if is_prelude_edge(edge, target_kind) {
                continue;
            }
            let root = match (*target, target_kind) {
                (_, PackageKind::Language(language)) => root_of_language(language)?,
                (target, PackageKind::Ordinary) => roots[&target],
            };
            dependencies.push(Dependency {
                name: edge.clone(),
                root,
            });
        }
        let root = db
            .add_source_root(
                SourceRootSpec::new(
                    format!("{MOUNT_VIRTUAL_ROOT}/{position}"),
                    SourceRootKind::Dynamic,
                )
                .named(name.clone())
                .depending_on(dependencies)
                .served_from(interface),
            )
            .map_err(|error| mount_error(format!("cannot mount package `{name}`: {error}")))?;
        roots.insert(mount, root);
    }
    for (alias, target) in &aliases {
        let mount = resolve(*target)?;
        let root = match mount_kind(mount) {
            PackageKind::Language(language) => root_of_language(language)?,
            PackageKind::Ordinary => roots[&mount],
        };
        db.add_dependency(
            workspace,
            Dependency {
                name: Name::new(alias.as_str()),
                root,
            },
        )
        .map_err(|error| mount_error(format!("cannot mount package `{alias}`: {error}")))?;
    }
    for (path, source) in &files {
        db.add_or_update_file_in(workspace, &runtime_source_virtual_path(path), source);
    }

    // 4. Check, export, lower.
    let collected = ProjectDiagnostics::collect(&db);
    let diagnostics: Vec<Diagnostic> = collected
        .iter()
        .map(|diagnostic| owned_diagnostic(&db, diagnostic))
        .collect();
    let Ok(world) = CheckedWorld::check(&collected, workspace) else {
        return Err(diagnostics);
    };
    let meta = world.export_interface();
    let module = baml_db::baml_compiler2_mir::lower_package_local(&db, workspace, OptLevel::Zero)
        .as_ref()
        .map_err(|error| {
            let lowering =
                baml_db::baml_compiler2_emit::package_lowering_error(&db, workspace, error);
            vec![Diagnostic::error("E_RUNTIME_LOWER", lowering.to_string())]
        })?
        .clone();
    let interface = meta
        .encode_artifact()
        .map_err(|error| vec![Diagnostic::error("E_RUNTIME_INTERFACE", error.to_string())])?;
    let bcu = module
        .encode_artifact()
        .map_err(|error| vec![Diagnostic::error("E_RUNTIME_INTERFACE", error.to_string())])?;
    drop(world);
    drop(collected);
    drop(db);

    // 5. Link: the host packages in their own order, then the dynamic
    // packages the compile reached, then the new package.
    let mut link_index: HashMap<Mount, PackageIdx> = (0..host.len())
        .map(|index| (Mount::Host(index), PackageIdx::new(index_u32(index))))
        .collect();
    let dynamic_order: Vec<usize> = ordered
        .iter()
        .filter_map(|mount| match mount {
            Mount::Dynamic(index) => Some(*index),
            Mount::Host(_) => None,
        })
        .collect();
    for (offset, &index) in dynamic_order.iter().enumerate() {
        link_index.insert(
            Mount::Dynamic(index),
            PackageIdx::new(index_u32(host.len() + offset)),
        );
    }
    let new_index = PackageIdx::new(index_u32(host.len() + dynamic_order.len()));
    // A runtime package's edges, as `edge_table` spells a package's: its own
    // edges, then one to every language package of the link.
    let language_edges: Vec<PackageEdge> = host
        .iter()
        .enumerate()
        .filter_map(|(index, package)| match package.kind {
            PackageKind::Language(language) => Some(PackageEdge {
                name: Name::new(language.manifest_name()),
                target: PackageIdx::new(index_u32(index)),
            }),
            PackageKind::Ordinary => None,
        })
        .collect();
    let with_language_edges = |mut edges: Vec<PackageEdge>| {
        for edge in &language_edges {
            if !edges.iter().any(|existing| existing.name == edge.name) {
                edges.push(edge.clone());
            }
        }
        edges
    };
    let mut inputs: Vec<MirPackageInput<'_>> = image.link_inputs();
    for &index in &dynamic_order {
        let package = &dynamic_packages[index];
        let edges = edges_of[&Mount::Dynamic(index)]
            .iter()
            .map(|(name, target)| PackageEdge {
                name: name.clone(),
                target: link_index[target],
            })
            .collect();
        let Decoded { meta, module } = &decoded[&index];
        inputs.push(MirPackageInput {
            display_name: Name::new(package.display_name.as_str()),
            kind: PackageKind::Ordinary,
            edges: with_language_edges(edges),
            meta,
            module,
        });
    }
    let new_edges = aliases
        .iter()
        .map(|(alias, target)| {
            Ok(PackageEdge {
                name: Name::new(alias.as_str()),
                target: link_index[&resolve(*target)?],
            })
        })
        .collect::<Result<Vec<_>, Vec<Diagnostic>>>()?;
    inputs.push(MirPackageInput {
        display_name: Name::new(display_name.as_str()),
        kind: PackageKind::Ordinary,
        edges: with_language_edges(new_edges),
        meta: &meta,
        module: &module,
    });
    let mut program = baml_mir_linker::link(&inputs, new_index)
        .map_err(|error| vec![Diagnostic::error("E_RUNTIME_LINK", error.to_string())])?;
    drop(inputs);
    baml_mir_linker::optimize(&mut program, opt);

    let mut origins = vec![PackageOrigin::Host; host.len()];
    origins.extend(
        dynamic_order
            .iter()
            .map(|&index| PackageOrigin::Dynamic(dynamic_packages[index].id)),
    );
    origins.push(PackageOrigin::New);

    Ok(CompiledPackage {
        display_name,
        interface,
        bcu,
        edges: aliases,
        program,
        package: new_index,
        origins,
        host_extent: image.id_extent(),
        diagnostics: diagnostics
            .into_iter()
            .filter(|diagnostic| !diagnostic.is_error())
            .collect(),
    })
}

impl IdRanges {
    /// The ranges package `package` occupies in `program`.
    pub(crate) fn of(program: &LinkedMirProgram, package: PackageIdx) -> Self {
        let linked = program.package(package);
        let impl_rules = rule_range(program, package);
        Self {
            type_defs: linked.type_def_range.clone(),
            globals: linked.global_range.clone(),
            funcs: linked.func_range.clone(),
            files: linked.file_range.clone(),
            impl_rules,
        }
    }
}

/// The impl rules of `package`, which the linker concatenates in package
/// order.
fn rule_range(program: &LinkedMirProgram, package: PackageIdx) -> Range<u32> {
    let start = program
        .impl_rules
        .iter()
        .position(|(owner, _)| *owner >= package)
        .unwrap_or(program.impl_rules.len());
    let end = program
        .impl_rules
        .iter()
        .position(|(owner, _)| *owner > package)
        .unwrap_or(program.impl_rules.len());
    index_u32(start)..index_u32(end)
}
