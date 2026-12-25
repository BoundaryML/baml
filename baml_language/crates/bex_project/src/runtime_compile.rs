//! Concrete runtime compiler assembled above the engine/compiler dependency
//! boundary.

use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::Arc,
};

use baml_base::{LangPackage, Name};
use baml_compiler_diagnostics::{
    DiagnosticIdentifierKind, DiagnosticMessageHighlight, DiagnosticMessageKind, DiagnosticPhase,
    Severity,
};
use baml_compiler2_emit::OptLevel;
use baml_compiler2_hir_ty::package_interface::{BcuMeta, PackageInterface, interface_digest};
use baml_db::{CheckedWorld, Dependency, ProjectDatabase, ProjectDiagnostics, SourceRootSpec};
use baml_parser::names::{Position, why_refused};
use baml_type::{
    WireName,
    wire::{DepSlot, Dependencies, Digest},
};
use bex_engine::RuntimeCompiler;
use bex_vm::RuntimeCompileArtifact;
use bex_vm_types::{
    RuntimeCompileDiagnostic, RuntimeCompileRequest, RuntimeDiagnosticAnnotation,
    RuntimeDiagnosticDetails, RuntimeDiagnosticHighlight, RuntimeDiagnosticHighlightKind,
    RuntimeDiagnosticPhase, RuntimeDiagnosticRelatedInfo, RuntimeDiagnosticSeverity,
    RuntimePackageMount, RuntimeSourceSpan, types::LocalName,
};
use indexmap::IndexMap;

const RUNTIME_VIRTUAL_ROOT: &str = "<runtime>";
const BUILTIN_VIRTUAL_ROOT: &str = "<builtin>";

/// Construct a compiler virtual path without consulting the host OS separator.
///
/// Runtime file names are identifiers in the compiler's slash-oriented path
/// domain, not native filesystem paths. Normalizing backslashes also keeps
/// requests produced on Windows stable when they cross a process boundary.
fn runtime_source_virtual_path(path: &str) -> PathBuf {
    let path = path.replace('\\', "/");
    PathBuf::from(format!(
        "{RUNTIME_VIRTUAL_ROOT}/{}",
        path.trim_start_matches('/')
    ))
}

/// Hide the synthetic runtime root in diagnostics using virtual-path rules.
fn runtime_relative_virtual_path(path: &Path) -> String {
    let normalized = path.to_string_lossy().replace('\\', "/");
    normalized
        .strip_prefix(RUNTIME_VIRTUAL_ROOT)
        .map(|path| path.strip_prefix('/').unwrap_or(path))
        .unwrap_or(&normalized)
        .to_string()
}

/// A mount-boundary failure as a diagnostic.
fn mount_diagnostic(code: &str, message: String) -> RuntimeCompileDiagnostic {
    RuntimeCompileDiagnostic {
        code: code.to_string(),
        message,
        severity: RuntimeDiagnosticSeverity::Error,
        span: None,
        details: None,
    }
}

/// Mount creation order: every package after the packages its edges reach
/// (Kahn's algorithm over the request's identity edges, request order among
/// the ready). `Err` names the offending edge: one reaching a package the
/// request omits, or the edges of a package inside a cycle.
fn mount_order(
    packages: &IndexMap<bex_vm_types::RuntimePackageIdentity, RuntimePackageMount>,
) -> Result<Vec<bex_vm_types::RuntimePackageIdentity>, String> {
    let references: Vec<Vec<usize>> = packages
        .iter()
        .enumerate()
        .map(|(index, (_, mount))| {
            mount
                .edges
                .iter()
                .map(|(name, edge)| {
                    packages.get_index_of(&edge.target).ok_or_else(|| {
                        format!("package {index}'s edge `{name}` reaches one the request omits")
                    })
                })
                .collect::<Result<Vec<_>, _>>()
        })
        .collect::<Result<Vec<_>, _>>()?;
    let mut placed = vec![false; packages.len()];
    let mut order = Vec::with_capacity(packages.len());
    while order.len() < packages.len() {
        let next = (0..packages.len())
            .find(|&i| !placed[i] && references[i].iter().all(|&dep| placed[dep]));
        match next {
            Some(i) => {
                placed[i] = true;
                order.push(
                    *packages
                        .get_index(i)
                        .map(|(id, _)| id)
                        .unwrap_or_else(|| unreachable!("the index came from the map")),
                );
            }
            None => {
                let stuck = (0..packages.len())
                    .filter(|&i| !placed[i])
                    .map(|i| {
                        let edges = packages
                            .get_index(i)
                            .map(|(_, mount)| mount.edges.keys().cloned().collect::<Vec<_>>())
                            .unwrap_or_default()
                            .join(", ");
                        format!("package {i} (edges: {edges})")
                    })
                    .collect::<Vec<_>>()
                    .join("; ");
                return Err(format!("packages reach each other in a cycle: {stuck}"));
            }
        }
    }
    Ok(order)
}

/// The wire interface of a package that had no compile, from its projected
/// surface (`bex_vm_types::RuntimeProjectedSurface`): its own class, enum
/// and alias rows, its impl rows, the declarations it re-exports by name,
/// and — for every re-exported edge — every export of the target, by the
/// target's path (`built` holds the targets' rows; the order the roots are
/// created in guarantees it). A name exported twice is E0011.
///
/// Every head of the surface is a [`MountHead`]: the mount's own by path,
/// another mount's through one of the mount's own edges, a language
/// package's by identity. The blob's dependency table is exactly those edges
/// — every one a direct entry carrying its target's digest (`digest_of`),
/// since a mount edge never reaches a language package — plus a prelude
/// entry for each language package a head names, under the package's fixed
/// name: the same table an export of a compiled package builds.
fn projected_interface(
    surface: &bex_vm_types::RuntimeProjectedSurface,
    edges: &IndexMap<Name, bex_vm_types::RuntimeMountEdge>,
    built: &IndexMap<bex_vm_types::RuntimePackageIdentity, PackageInterface<WireName>>,
    digest_of: &dyn Fn(bex_vm_types::RuntimePackageIdentity) -> Digest,
) -> Result<BcuMeta, RuntimeCompileDiagnostic> {
    use baml_compiler2_hir_ty::package_interface::{
        ExportedClassBody, ExportedFieldAttrs, ExportedImpl, ExportedImplOrigin, ExportedType,
        ReExport,
    };
    use bex_vm_types::MountHead;

    /// The blob's dependency table under construction: a slot per edge of
    /// the mount, in edge order, then a prelude slot per language package the
    /// surface names, in first-use order. An edge is found by its name and a
    /// prelude slot by its package, each in its own table, so neither lookup
    /// can answer with the other's entry.
    struct Slots {
        edges: Vec<(Name, Digest)>,
        /// Each language package's slot index, by its position in
        /// [`LangPackage::ALL`]; `None` until the surface names it.
        prelude: [Option<usize>; LangPackage::ALL.len()],
    }

    impl Slots {
        fn edge(&self, edge: &Name) -> Result<DepSlot, RuntimeCompileDiagnostic> {
            self.edges
                .iter()
                .position(|(slotted, _)| slotted == edge)
                .map(DepSlot::of_dependency_index)
                .ok_or_else(|| {
                    mount_diagnostic(
                        "E_RUNTIME_MOUNT",
                        format!(
                            "the projected surface names a declaration through `{edge}`, which \
                             is no edge of the mount"
                        ),
                    )
                })
        }

        /// The slot of the language package `package`, by identity: the
        /// next index past the edges on first use.
        fn prelude(&mut self, package: LangPackage) -> DepSlot {
            let next = self.edges.len() + self.prelude.iter().flatten().count();
            let index = *self.prelude[package as usize].get_or_insert(next);
            DepSlot::of_dependency_index(index)
        }

        /// The table in slot order: the edges, then the prelude slots in
        /// the order they were handed out.
        fn locators(self) -> Dependencies {
            let mut prelude: Vec<(usize, LangPackage)> = LangPackage::ALL
                .into_iter()
                .filter_map(|package| Some((self.prelude[package as usize]?, package)))
                .collect();
            prelude.sort_unstable_by_key(|(index, _)| *index);
            let mut table = Dependencies::default();
            for (edge, digest) in self.edges {
                table.add_direct(edge, digest);
            }
            for (_, package) in prelude {
                table.add_language(package);
            }
            table
        }

        fn wire(&mut self, head: &MountHead) -> Result<WireName, RuntimeCompileDiagnostic> {
            match head {
                MountHead::Own(path) => {
                    Ok(WireName::own(path.namespace.clone(), path.name.clone()))
                }
                MountHead::Edge { edge, path } => Ok(WireName::qualified(
                    self.edge(edge)?,
                    path.namespace.clone(),
                    path.name.clone(),
                )),
                MountHead::Prelude { package, path } => Ok(WireName::qualified(
                    self.prelude(*package),
                    path.namespace.clone(),
                    path.name.clone(),
                )),
            }
        }

        fn wire_ty(
            &mut self,
            ty: &baml_type::Ty<MountHead>,
        ) -> Result<baml_type::Ty<WireName>, RuntimeCompileDiagnostic> {
            ty.try_map_heads(&mut |head| self.wire(head))
        }
    }

    let mut slots = Slots {
        prelude: [None; LangPackage::ALL.len()],
        edges: edges
            .iter()
            .map(|(edge, mount_edge)| {
                // A mount edge never reaches a language package (the prelude
                // never crosses the seam), so every edge is a digested entry.
                let digest = match mount_edge.kind {
                    bex_vm_types::types::EdgeKind::Dependency
                    | bex_vm_types::types::EdgeKind::ReExported => digest_of(mount_edge.target),
                };
                (edge.clone(), digest)
            })
            .collect(),
    };

    let mut interface = PackageInterface::<WireName> {
        types: IndexMap::new(),
        functions: IndexMap::new(),
        values: IndexMap::new(),
        throw_sets: baml_compiler2_hir_ty::package_interface::FunctionThrowSets::default(),
        namespaces: std::collections::BTreeSet::default(),
        impls: Vec::new(),
        reexports: IndexMap::new(),
    };
    let duplicate = |name: &LocalName| {
        mount_diagnostic("E0011", format!("duplicate exported type name `{name}`"))
    };
    let exported = |interface: &PackageInterface<WireName>, name: &LocalName| {
        interface.lookup_type(&name.namespace, &name.name).is_some()
            || interface
                .lookup_function(&name.namespace, &name.name)
                .is_some()
            || interface
                .lookup_reexport(&name.namespace, &name.name)
                .is_some()
    };
    let add_row = |interface: &mut PackageInterface<WireName>,
                   name: &LocalName,
                   row: ExportedType<WireName>|
     -> Result<(), RuntimeCompileDiagnostic> {
        if exported(interface, name) {
            return Err(duplicate(name));
        }
        interface.namespaces.insert(name.namespace.clone());
        interface
            .types
            .entry(name.namespace.clone())
            .or_default()
            .insert(name.name.clone(), row);
        Ok(())
    };
    for class in &surface.classes {
        let name = LocalName {
            namespace: Vec::new(),
            name: class.name.clone(),
        };
        let fields = class
            .fields
            .iter()
            .map(|(name, ty, attrs)| {
                Ok((
                    name.clone(),
                    slots.wire_ty(ty)?,
                    ExportedFieldAttrs {
                        alias: attrs.alias.clone(),
                        description: attrs.description.clone(),
                        docstring: attrs.docstring.clone(),
                        ..Default::default()
                    },
                ))
            })
            .collect::<Result<Vec<_>, RuntimeCompileDiagnostic>>()?;
        add_row(
            &mut interface,
            &name,
            ExportedType::Class {
                qtn: WireName::own(Vec::new(), class.name.clone()),
                docstring: class.docstring.clone(),
                // A class built at run time keeps its state in its fields.
                body: ExportedClassBody::Fields(fields),
                methods: Vec::new(),
                generic_params: Vec::new(),
                generic_param_bounds: Vec::new(),
                is_panic: false,
                crossing: baml_type::ClassCrossing::Fields,
                json_omit_nulls: false,
            },
        )?;
    }
    for enm in &surface.enums {
        let name = LocalName {
            namespace: Vec::new(),
            name: enm.name.clone(),
        };
        add_row(
            &mut interface,
            &name,
            ExportedType::Enum {
                qtn: WireName::own(Vec::new(), enm.name.clone()),
                docstring: enm.docstring.clone(),
                variants: enm.variants.iter().map(|(name, _)| name.clone()).collect(),
                variant_attrs: enm
                    .variants
                    .iter()
                    .map(|(_, attrs)| {
                        baml_compiler2_hir_ty::package_interface::ExportedEnumVariantAttrs {
                            docstring: attrs.docstring.clone(),
                            json_rename: attrs.json_rename.clone(),
                        }
                    })
                    .collect(),
            },
        )?;
    }
    for alias in &surface.aliases {
        let resolved = slots.wire_ty(&alias.ty)?;
        add_row(
            &mut interface,
            &alias.name,
            ExportedType::TypeAlias {
                qtn: WireName::own(alias.name.namespace.clone(), alias.name.name.clone()),
                generic_params: Vec::new(),
                generic_param_bounds: Vec::new(),
                resolved,
            },
        )?;
    }
    let add_reexport = |interface: &mut PackageInterface<WireName>,
                        name: &LocalName,
                        reexport: ReExport<WireName>|
     -> Result<(), RuntimeCompileDiagnostic> {
        if exported(interface, name) {
            return Err(duplicate(name));
        }
        interface.namespaces.insert(name.namespace.clone());
        interface
            .reexports
            .entry(name.namespace.clone())
            .or_default()
            .insert(name.name.clone(), reexport);
        Ok(())
    };
    for reexport in &surface.reexports {
        let of = slots.wire(&reexport.of)?;
        let entry = match reexport.kind {
            bex_vm_types::RuntimeReExportKind::Class
            | bex_vm_types::RuntimeReExportKind::Enum
            | bex_vm_types::RuntimeReExportKind::Interface
            | bex_vm_types::RuntimeReExportKind::TypeAlias => ReExport::Type(of),
        };
        add_reexport(&mut interface, &reexport.name, entry)?;
    }
    // Every export of a re-exported edge's target, by the target's own path
    // — its rows and its re-exports alike; a re-export of a re-export is
    // followed at resolution.
    for (edge, mount_edge) in edges {
        if mount_edge.kind != bex_vm_types::types::EdgeKind::ReExported {
            continue;
        }
        let target = built.get(&mount_edge.target).ok_or_else(|| {
            mount_diagnostic(
                "E_RUNTIME_MOUNT",
                "a re-exported package is mounted after the package re-exporting it".to_string(),
            )
        })?;
        let slot = slots.edge(edge)?;
        let spell = |namespace: &[Name], name: &Name| {
            WireName::qualified(slot, namespace.to_vec(), name.clone())
        };
        for (namespace, items) in &target.types {
            for name in items.keys() {
                add_reexport(
                    &mut interface,
                    &LocalName {
                        namespace: namespace.clone(),
                        name: name.clone(),
                    },
                    ReExport::Type(spell(namespace, name)),
                )?;
            }
        }
        for (namespace, items) in &target.functions {
            for name in items.keys() {
                add_reexport(
                    &mut interface,
                    &LocalName {
                        namespace: namespace.clone(),
                        name: name.clone(),
                    },
                    ReExport::Function(spell(namespace, name)),
                )?;
            }
        }
        for (namespace, items) in &target.reexports {
            for (name, reexport) in items {
                let entry = match reexport {
                    ReExport::Type(_) => ReExport::Type(spell(namespace, name)),
                    ReExport::Function(_) => ReExport::Function(spell(namespace, name)),
                };
                add_reexport(
                    &mut interface,
                    &LocalName {
                        namespace: namespace.clone(),
                        name: name.clone(),
                    },
                    entry,
                )?;
            }
        }
    }
    for rule in &surface.impls {
        let generics = rule
            .interface
            .generics
            .iter()
            .map(|ty| slots.wire_ty(ty))
            .collect::<Result<Vec<_>, RuntimeCompileDiagnostic>>()?;
        let associated_types = rule
            .interface
            .associated_types
            .iter()
            .map(|(name, ty)| Ok((name.clone(), slots.wire_ty(ty)?)))
            .collect::<Result<Vec<_>, RuntimeCompileDiagnostic>>()?;
        interface.impls.push(ExportedImpl {
            // The bindings are the row's `associated_types`; the header
            // names the interface and its arguments only, exactly as a
            // source impl's does.
            associated_types,
            interface: baml_type::Interface::new(
                slots.wire(&rule.interface.name)?,
                generics.into(),
                Box::new([]),
            ),
            for_ty_pattern: slots.wire_ty(&rule.for_ty)?,
            generic_params: Vec::new(),
            param_bounds: Vec::new(),
            field_links: rule.field_links.clone(),
            origin: ExportedImplOrigin::OutOfBody,
            methods: Vec::new(),
        });
    }
    Ok(BcuMeta {
        // Two runtime objects of one shape (two `reflect.Class.new("Token", {})`)
        // are two mounts, so the claim carries the object's own identity. The
        // name this request mounts it under must stay out: a package compiled
        // against it recorded this digest, and may be mounted again beside it
        // under any alias.
        claimed: baml_base::ClaimedIdentity {
            registry: Some("__runtime_mount".to_owned()),
            name: Some(surface.identity.as_i64().to_string()),
            ..baml_base::ClaimedIdentity::default()
        },
        compiler_version: baml_compiler2_hir_ty::package_interface::COMPILER_VERSION.to_owned(),
        dependencies: slots.locators(),
        rows: interface,
    }
    .in_deterministic_form())
}

/// The names the roots of a request take, made distinct: an aliased package
/// is named by its first alias; a package no alias reaches — one a mount's
/// edges reach — by the first edge name reaching it; either suffixed with
/// `$k` when the name is taken. A root's name is display metadata and what
/// the program spells its declarations by where no edge reaches it; it
/// resolves nothing — a package reaches itself as `root` only — so it may
/// coincide with one of the package's own edge names. Every declaration a
/// consumer can write is spelled through an edge or a re-export.
fn root_names(
    packages: &IndexMap<bex_vm_types::RuntimePackageIdentity, RuntimePackageMount>,
    aliases: &IndexMap<String, bex_vm_types::RuntimePackageIdentity>,
) -> IndexMap<bex_vm_types::RuntimePackageIdentity, Name> {
    let mut taken: HashSet<Name> = HashSet::new();
    let mut names: IndexMap<bex_vm_types::RuntimePackageIdentity, Name> = IndexMap::new();
    let mut claim = |taken: &mut HashSet<Name>,
                     identity: bex_vm_types::RuntimePackageIdentity,
                     preferred: &Name| {
        if names.contains_key(&identity) {
            return;
        }
        let mut candidate = preferred.clone();
        let mut suffix = 1;
        while taken.contains(&candidate) || why_refused(&candidate, Position::Dependency).is_some()
        {
            candidate = Name::new(format!("{preferred}${suffix}"));
            suffix += 1;
        }
        taken.insert(candidate.clone());
        names.insert(identity, candidate);
    };
    for (alias, identity) in aliases {
        claim(&mut taken, *identity, &Name::new(alias.as_str()));
    }
    for mount in packages.values() {
        for (edge, mount_edge) in &mount.edges {
            claim(&mut taken, mount_edge.target, edge);
        }
    }
    names
}

/// Stateless compiler provider. A fresh database is allocated inside every
/// [`RuntimeCompiler::compile`] call and dropped before the call returns.
#[derive(Debug, Default)]
struct ProjectRuntimeCompiler;

pub(crate) fn runtime_compiler() -> Arc<dyn RuntimeCompiler> {
    Arc::new(ProjectRuntimeCompiler)
}

fn owned_diagnostic(
    db: &ProjectDatabase,
    diagnostic: &baml_compiler_diagnostics::Diagnostic,
) -> RuntimeCompileDiagnostic {
    fn owned_span(db: &ProjectDatabase, span: baml_base::Span) -> Option<RuntimeSourceSpan> {
        db.file_id_to_path(span.file_id)
            .map(|path| RuntimeSourceSpan {
                file: runtime_relative_virtual_path(path),
                start: usize::from(span.range.start()),
                end: usize::from(span.range.end()),
            })
    }

    fn highlight_kind(kind: DiagnosticMessageKind) -> RuntimeDiagnosticHighlightKind {
        match kind {
            DiagnosticMessageKind::Identifier(DiagnosticIdentifierKind::Type) => {
                RuntimeDiagnosticHighlightKind::IdentifierType
            }
            DiagnosticMessageKind::Identifier(DiagnosticIdentifierKind::Function) => {
                RuntimeDiagnosticHighlightKind::IdentifierFunction
            }
            DiagnosticMessageKind::Identifier(DiagnosticIdentifierKind::Field) => {
                RuntimeDiagnosticHighlightKind::IdentifierField
            }
            DiagnosticMessageKind::Identifier(DiagnosticIdentifierKind::Variable) => {
                RuntimeDiagnosticHighlightKind::IdentifierVariable
            }
            DiagnosticMessageKind::Identifier(DiagnosticIdentifierKind::EnumVariant) => {
                RuntimeDiagnosticHighlightKind::IdentifierEnumVariant
            }
            DiagnosticMessageKind::Identifier(DiagnosticIdentifierKind::Attribute) => {
                RuntimeDiagnosticHighlightKind::IdentifierAttribute
            }
            DiagnosticMessageKind::TypeExpression => RuntimeDiagnosticHighlightKind::TypeExpression,
            DiagnosticMessageKind::Code => RuntimeDiagnosticHighlightKind::Code,
        }
    }

    fn owned_text(
        text: &str,
        highlights: &[DiagnosticMessageHighlight],
    ) -> (String, Vec<RuntimeDiagnosticHighlight>) {
        let rendered = text.to_string();
        let highlights = highlights
            .iter()
            .filter_map(|highlight| {
                let start = usize::try_from(highlight.start).ok()?;
                let end = usize::try_from(highlight.end).ok()?;
                if start > end
                    || end > text.len()
                    || !text.is_char_boundary(start)
                    || !text.is_char_boundary(end)
                {
                    return None;
                }
                Some(RuntimeDiagnosticHighlight {
                    start: u32::try_from(start).ok()?,
                    end: u32::try_from(end).ok()?,
                    kind: highlight_kind(highlight.kind),
                })
            })
            .collect();
        (rendered, highlights)
    }

    let span = diagnostic
        .primary_span()
        .and_then(|span| owned_span(db, span));
    let (headline, message_highlights) =
        owned_text(&diagnostic.message, &diagnostic.message_highlights);
    let primary_label = diagnostic
        .annotations
        .iter()
        .find(|annotation| annotation.is_primary)
        .and_then(|annotation| annotation.message.as_deref())
        .map(|label| owned_text(label, &[]).0);
    let annotations = diagnostic
        .annotations
        .iter()
        .filter_map(|annotation| {
            let span = owned_span(db, annotation.span)?;
            let (message, message_highlights) = annotation.message.as_deref().map_or_else(
                || (None, Vec::new()),
                |message| {
                    let (message, highlights) = owned_text(message, &annotation.message_highlights);
                    (Some(message), highlights)
                },
            );
            Some(RuntimeDiagnosticAnnotation {
                span,
                message,
                message_highlights,
                is_primary: annotation.is_primary,
            })
        })
        .collect();
    let related_info = diagnostic
        .related_info
        .iter()
        .filter_map(|related| {
            let span = owned_span(db, related.span).or_else(|| {
                related.file_path.as_ref().map(|file| RuntimeSourceSpan {
                    file: file.clone(),
                    start: usize::from(related.span.range.start()),
                    end: usize::from(related.span.range.end()),
                })
            })?;
            let (message, message_highlights) =
                owned_text(&related.message, &related.message_highlights);
            Some(RuntimeDiagnosticRelatedInfo {
                span,
                message,
                message_highlights,
                file_path: related.file_path.clone(),
            })
        })
        .collect();
    RuntimeCompileDiagnostic {
        code: diagnostic.code().to_string(),
        message: diagnostic.message_with_primary_label().into_owned(),
        severity: match diagnostic.severity {
            Severity::Error => RuntimeDiagnosticSeverity::Error,
            Severity::Warning => RuntimeDiagnosticSeverity::Warning,
            Severity::Info => RuntimeDiagnosticSeverity::Info,
        },
        span,
        details: Some(Box::new(RuntimeDiagnosticDetails {
            headline,
            primary_label,
            phase: match diagnostic.phase {
                DiagnosticPhase::Parse => RuntimeDiagnosticPhase::Parse,
                DiagnosticPhase::Hir => RuntimeDiagnosticPhase::Hir,
                DiagnosticPhase::Validation => RuntimeDiagnosticPhase::Validation,
                DiagnosticPhase::Type => RuntimeDiagnosticPhase::Type,
            },
            message_highlights,
            annotations,
            related_info,
        })),
    }
}

/// The level a runtime compile emits at.
const OPT_LEVEL: OptLevel = OptLevel::One;

impl RuntimeCompiler for ProjectRuntimeCompiler {
    fn declaration_fingerprints(
        &self,
        files: &indexmap::IndexMap<String, String>,
    ) -> bex_vm_types::DeclFingerprints {
        crate::hotswap_fingerprint::declaration_fingerprints(
            files
                .iter()
                .map(|(path, text)| (path.as_str(), text.as_str())),
        )
    }

    fn compile(
        &self,
        request: RuntimeCompileRequest,
    ) -> Result<RuntimeCompileArtifact, Vec<RuntimeCompileDiagnostic>> {
        let RuntimeCompileRequest {
            files,
            packages,
            aliases,
            record_build,
        } = request;
        let stdlib = crate::precompiled_stdlib::load().map_err(|message| {
            vec![RuntimeCompileDiagnostic {
                code: "E_RUNTIME_STDLIB".to_string(),
                message,
                severity: RuntimeDiagnosticSeverity::Error,
                span: None,
                details: None,
            }]
        })?;
        // This local is the transience guarantee: no handle to `db` occurs in
        // either return type, and all retained values below are deep-owned.
        // The stdlib arrives as precompiled interface blobs (never as source):
        // its roots are served from those interfaces and hold no files.
        let mut db = ProjectDatabase::new();
        db.ensure_precompiled_stdlib(&stdlib.interfaces);
        let workspace = db
            .add_source_root(SourceRootSpec::new(
                RUNTIME_VIRTUAL_ROOT,
                baml_base::SourceRootKind::Workspace,
            ))
            .unwrap_or_else(|e| unreachable!("fresh database accepts one workspace root: {e}"));
        // One root per package OBJECT, served from its interface (the
        // semantic authority) and holding no files, created after the
        // packages its edges reach so a re-export resolves to a root that
        // exists. A root is `Dynamic` (runtime-loaded), so it sorts after
        // every statically compiled root. The consumer reaches the packages
        // it mounted under its aliases; a package only an edge reaches has a
        // root all the same, since a consumer names a re-exported
        // declaration by the package it is defined in.
        let mount_error = |name: &Name, error: &dyn std::fmt::Display| {
            vec![mount_diagnostic(
                "E_RUNTIME_MOUNT",
                format!("cannot mount package `{name}`: {error}"),
            )]
        };
        let names = root_names(&packages, &aliases);
        let mut mount_roots: IndexMap<bex_vm_types::RuntimePackageIdentity, baml_base::SourceRoot> =
            IndexMap::new();
        let mut built: IndexMap<bex_vm_types::RuntimePackageIdentity, PackageInterface<WireName>> =
            IndexMap::new();
        for identity in mount_order(&packages)
            .map_err(|error| vec![mount_diagnostic("E_RUNTIME_MOUNT", error)])?
        {
            let mount = &packages[&identity];
            let name = names[&identity].clone();
            let (interface, blob) = match &mount.surface {
                bex_vm_types::RuntimeMountSurface::Compiled(blob) => {
                    let interface = BcuMeta::decode_artifact(blob)
                        .map_err(|error| mount_error(&name, &error))?;
                    (interface.rows, blob.clone())
                }
                bex_vm_types::RuntimeMountSurface::Projected(surface) => {
                    // Every edge's target is mounted already (`mount_order`),
                    // so its digest is the digest of the root serving it.
                    let interface =
                        projected_interface(surface, &mount.edges, &built, &|identity| {
                            interface_digest(&db, mount_roots[&identity])
                        })
                        .map_err(|diagnostic| vec![diagnostic])?;
                    let blob = baml_artifact::encode(
                        baml_artifact::ArtifactKind::PackageInterface,
                        &interface,
                    )
                    .map_err(|error| mount_error(&name, &error))?;
                    (interface.rows, blob)
                }
            };
            let edges = mount
                .edges
                .iter()
                .map(|(edge, mount_edge)| Dependency {
                    name: edge.clone(),
                    root: mount_roots[&mount_edge.target],
                })
                .collect();
            let root = db
                .add_source_root(
                    SourceRootSpec::new(
                        format!("{BUILTIN_VIRTUAL_ROOT}/mounts/{}", mount_roots.len()),
                        baml_base::SourceRootKind::Dynamic,
                    )
                    .named(name.clone())
                    .depending_on(edges)
                    .served_from(blob),
                )
                .map_err(|error| mount_error(&name, &error))?;
            mount_roots.insert(identity, root);
            built.insert(identity, interface);
        }
        for (alias, identity) in &aliases {
            let alias = Name::new(alias.as_str());
            db.add_dependency(
                workspace,
                Dependency {
                    name: alias.clone(),
                    root: mount_roots[identity],
                },
            )
            .map_err(|error| mount_error(&alias, &error))?;
        }
        for (path, source) in files {
            // Runtime input names are package-relative. Mounting them beneath
            // the synthetic root makes `foo/` namespace derivation behave
            // exactly like an ordinary project without exposing the synthetic
            // prefix in diagnostics.
            let virtual_path = runtime_source_virtual_path(&path);
            db.add_or_update_file_in(workspace, &virtual_path, &source)
                .map_err(|_| {
                    let name = format!("`{path}` does not name a file within the package");
                    vec![mount_diagnostic("E_RUNTIME_SOURCE_PATH", name)]
                })?;
        }

        let collected = ProjectDiagnostics::collect(&db);
        let diagnostics: Vec<_> = collected
            .iter()
            .map(|diagnostic| owned_diagnostic(&db, diagnostic))
            .collect();
        // The one gate: the world's check decides, and a refused world
        // reports every diagnostic the collection made.
        let Ok(world) = CheckedWorld::check(&collected, workspace) else {
            return Err(diagnostics);
        };

        let interface = world.export_interface();
        let interface_blob =
            baml_artifact::encode(baml_artifact::ArtifactKind::PackageInterface, &interface)
                .map_err(|error| {
                    vec![RuntimeCompileDiagnostic {
                        code: "E_RUNTIME_INTERFACE".to_string(),
                        message: error.to_string(),
                        severity: RuntimeDiagnosticSeverity::Error,
                        span: None,
                        details: None,
                    }]
                })?;
        let emit_error = |error: baml_compiler2_emit::LoweringError| {
            vec![RuntimeCompileDiagnostic {
                code: "E_RUNTIME_EMIT".to_string(),
                message: error.to_string(),
                severity: RuntimeDiagnosticSeverity::Error,
                span: None,
                details: None,
            }]
        };
        let opt = OPT_LEVEL;
        let emitted = world.emit_package(opt).map_err(emit_error)?;
        // A compiled package is a build of its own.
        let build = match (record_build, &emitted.record.metadata) {
            (Some(record), Some(metadata)) => crate::build::registration(
                &db,
                workspace,
                metadata,
                crate::build::BuildFacts {
                    build_id: crate::build::new_build_id(),
                    timestamp_unix_ns: crate::build::unix_now_ns(),
                    origin: btel_types::BuildOrigin::Dynamic,
                    git: None,
                    program: None,
                },
            )
            .ok()
            .map(|mut build| {
                if !record.upload_source {
                    build.source = None;
                }
                Box::new(build)
            }),
            _ => None,
        };
        Ok(RuntimeCompileArtifact {
            emitted,
            interface_blob,
            diagnostics,
            build,
        })
    }
}

#[cfg(test)]
mod tests {
    use baml_compiler_diagnostics::{Diagnostic, DiagnosticId, DiagnosticText};
    use baml_compiler2_hir::file_package::file_package;

    use super::*;

    #[test]
    fn runtime_diagnostic_retains_structured_compiler_metadata() {
        let mut db = ProjectDatabase::new();
        let workspace = db
            .add_source_root(SourceRootSpec::new(
                RUNTIME_VIRTUAL_ROOT,
                baml_base::SourceRootKind::Workspace,
            ))
            .unwrap();
        let primary_file = db
            .add_or_update_file_in(
                workspace,
                &runtime_source_virtual_path("primary.baml"),
                "0123456789",
            )
            .unwrap();
        let related_file = db
            .add_or_update_file_in(
                workspace,
                &runtime_source_virtual_path("related.baml"),
                "abcdefghij",
            )
            .unwrap();
        let primary = baml_base::Span::new(
            primary_file.file_id(&db),
            text_size::TextRange::new(1.into(), 4.into()),
        );
        let secondary = baml_base::Span::new(
            related_file.file_id(&db),
            text_size::TextRange::new(2.into(), 5.into()),
        );
        let diagnostic = Diagnostic::warning(
            DiagnosticId::TypeMismatch,
            DiagnosticText::new()
                .text("cannot use ")
                .type_expr("string")
                .text(" here"),
        )
        .with_primary(
            primary,
            DiagnosticText::new().text("expected ").type_expr("int"),
        )
        .with_secondary(
            secondary,
            DiagnosticText::new()
                .text("value declared as ")
                .type_expr("string"),
        )
        .with_related(
            secondary,
            DiagnosticText::new().text("declaration of ").code("value"),
        )
        .with_phase(DiagnosticPhase::Type);

        let owned = owned_diagnostic(&db, &diagnostic);
        assert_eq!(owned.severity, RuntimeDiagnosticSeverity::Warning);
        assert_eq!(owned.message, "cannot use `string` here: expected `int`");
        assert_eq!(
            owned.span,
            Some(RuntimeSourceSpan {
                file: "primary.baml".to_string(),
                start: 1,
                end: 4,
            })
        );
        let details = owned.details.expect("source diagnostics retain detail");
        assert_eq!(details.phase, RuntimeDiagnosticPhase::Type);
        assert_eq!(details.headline, "cannot use `string` here");
        assert_eq!(details.primary_label.as_deref(), Some("expected `int`"));
        assert_eq!(details.message_highlights.len(), 1);
        assert_eq!(
            details.message_highlights[0].kind,
            RuntimeDiagnosticHighlightKind::TypeExpression
        );
        assert_eq!(details.annotations.len(), 2);
        assert!(details.annotations[0].is_primary);
        assert_eq!(details.annotations[0].message_highlights.len(), 1);
        assert!(!details.annotations[1].is_primary);
        assert_eq!(details.annotations[1].span.file, "related.baml");
        assert_eq!(details.related_info.len(), 1);
        assert_eq!(details.related_info[0].message, "declaration of `value`");
        assert_eq!(details.related_info[0].message_highlights.len(), 1);
        assert_eq!(details.related_info[0].span.file, "related.baml");
    }

    /// The errors, as `code message`, of compiling `files` at runtime.
    fn compile_errors(files: &[(&str, &str)]) -> Vec<String> {
        let request = RuntimeCompileRequest {
            files: files
                .iter()
                .map(|(path, text)| (path.to_string(), text.to_string()))
                .collect(),
            packages: IndexMap::default(),
            aliases: IndexMap::default(),
            record_build: None,
        };
        match ProjectRuntimeCompiler.compile(request) {
            Ok(_) => Vec::new(),
            Err(diagnostics) => diagnostics
                .into_iter()
                .map(|diagnostic| format!("{} {}", diagnostic.code, diagnostic.message))
                .collect(),
        }
    }

    #[test]
    fn runtime_folders_are_namespaces() {
        let main = "function id(c: root.oauth.Client) -> string { c.id }";
        let client = "class Client { id string }";
        for folder in ["oauth", "_shared/oauth", "oauth/_client"] {
            let path = format!("{folder}/client.baml");
            assert_eq!(
                compile_errors(&[("main.baml", main), (path.as_str(), client)]),
                [] as [&str; 0],
                "{folder}"
            );
        }
        let errors = compile_errors(&[("main.baml", main), ("ns_oauth/client.baml", client)]);
        let [error] = errors.as_slice() else {
            panic!("{errors:?}");
        };
        assert!(
            error.starts_with(
                "E0197 a namespace is named exactly like its folder: rename `ns_oauth/` to `oauth/`"
            ),
            "{error}"
        );
    }

    #[test]
    fn runtime_virtual_paths_are_slash_oriented() {
        let source = runtime_source_virtual_path(r"tools\nested\main.baml");
        assert_eq!(source.to_string_lossy(), "<runtime>/tools/nested/main.baml");
        assert!(!source.to_string_lossy().contains('\\'));
    }

    #[test]
    fn runtime_virtual_paths_derive_packages_and_namespaces() {
        let mut db = ProjectDatabase::new();
        let workspace = db
            .add_source_root(SourceRootSpec::new(
                RUNTIME_VIRTUAL_ROOT,
                baml_base::SourceRootKind::Workspace,
            ))
            .unwrap();

        let source = db
            .add_or_update_file_in(
                workspace,
                &runtime_source_virtual_path(r"tools\nested\main.baml"),
                "",
            )
            .unwrap();
        let source_package = file_package(&db, source);
        assert_eq!(source_package.root, workspace);
        assert_eq!(
            source_package
                .namespace_path
                .iter()
                .map(Name::as_str)
                .collect::<Vec<_>>(),
            ["tools", "nested"]
        );
    }

    #[test]
    fn runtime_diagnostic_paths_tolerate_backslashes() {
        assert_eq!(
            runtime_relative_virtual_path(Path::new(r"<runtime>\tools\main.baml")),
            "tools/main.baml"
        );
        assert_eq!(
            runtime_relative_virtual_path(Path::new("<runtime>/main.baml")),
            "main.baml"
        );
        assert_eq!(
            runtime_relative_virtual_path(Path::new(RUNTIME_VIRTUAL_ROOT)),
            ""
        );
    }
}
