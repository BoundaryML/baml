//! [`HostImage`]: what a running program carries so that new code can be
//! compiled and linked against it.

use std::collections::BTreeMap;

use baml_bcu::{BcuMeta, BcuModule, mir::OptLevel};
use baml_db::{CheckedWorld, LangPackage, Name};
use baml_mir_linker::{
    LinkedMirProgram, MirLinkError, MirPackageInput, PackageEdge, PackageIdx, PackageKind,
};
use borsh::{BorshDeserialize, BorshSerialize};

use crate::ids::IdExtent;

/// Version of the [`HostImage`] payload layout inside its artifact envelope.
/// The envelope itself (`baml_artifact`, kind `HostImage`) also checks the
/// artifact format and the toolchain that wrote it.
const IMAGE_VERSION: u32 = 1;

/// One package of the host program's link, in link order.
#[derive(Debug, Clone, PartialEq)]
pub struct HostPackage {
    /// The label the host's link recorded for the package.
    pub display_name: Name,
    /// Language prelude package or ordinary package.
    pub kind: PackageKind,
    /// Dependency edges, by name, as indices into [`HostImage::packages`].
    pub edges: Vec<PackageEdge>,
    /// The package's interface (`.bmeta`). A dependent compiles against it
    /// and the linker checks dependents' digests of it.
    pub meta: BcuMeta,
    /// The package's O0 compilation unit (`.bcu`).
    pub module: BcuModule,
}

/// Everything a running program must carry so that `reflect.Package.compile`
/// can compile new code against it and link the result with the program's
/// own packages.
///
/// `packages` is exactly the input the host's own MIR link received
/// (`CheckedWorld::program_packages`), in the same order. Linking these
/// packages alone reproduces the host's unoptimized `LinkedMirProgram`
/// ([`Self::link`]); appending more packages after them leaves every host id
/// unchanged.
#[derive(Debug, Clone, PartialEq)]
pub struct HostImage {
    /// Interface of every standard-library package, keyed by its fixed
    /// package name, in the raw Borsh form the precompiled stdlib uses. The
    /// compile database serves its stdlib roots from these.
    stdlib: BTreeMap<String, Vec<u8>>,
    packages: Vec<HostPackage>,
    root: PackageIdx,
    opt: OptLevel,
}

/// Why a [`HostImage`] could not be built or decoded.
#[derive(Debug, thiserror::Error)]
pub enum HostImageError {
    #[error("the host program could not be lowered: {0}")]
    Lower(String),
    #[error("host image artifact: {0}")]
    Artifact(#[from] baml_artifact::Error),
    #[error("host image is malformed: {0}")]
    Malformed(String),
    #[error("host image version {found} is not supported (expected {IMAGE_VERSION})")]
    Version { found: u32 },
    #[error("invalid LZ4 frame: {0}")]
    Compression(String),
}

#[derive(BorshSerialize, BorshDeserialize)]
struct WireImage {
    version: u32,
    opt: OptLevel,
    root: u32,
    stdlib: Vec<(String, Vec<u8>)>,
    packages: Vec<WirePackage>,
}

#[derive(BorshSerialize, BorshDeserialize)]
struct WirePackage {
    name: String,
    language: Option<LangPackage>,
    edges: Vec<(String, u32)>,
    /// Borsh `BcuMeta`. `None` for a language package, whose interface is
    /// the `stdlib` entry of the same name.
    meta: Option<Vec<u8>>,
    /// Borsh `BcuModule`.
    module: Vec<u8>,
}

fn malformed(message: impl Into<String>) -> HostImageError {
    HostImageError::Malformed(message.into())
}

impl HostImage {
    /// Build the image of `world`'s program from the same per-package inputs
    /// `CheckedWorld::compile_linked_mir` links, and record `opt`, the level
    /// the host program was optimized at (the default level for runtime
    /// compiles against this image).
    ///
    /// # Errors
    ///
    /// [`HostImageError::Lower`] when a package fails to lower, and
    /// [`HostImageError::Malformed`] when a language package's interface
    /// differs from the one the standard library exports.
    pub fn build(world: &CheckedWorld<'_>, opt: OptLevel) -> Result<Self, HostImageError> {
        let program = world
            .program_packages()
            .map_err(|error| HostImageError::Lower(error.describe(world.db())))?;
        let stdlib = baml_db::stdlib_prefix::stdlib_interfaces(world.db());
        let root = program.root;
        let packages = program
            .packages
            .into_iter()
            .map(|package| {
                let (meta, module) = package.artifacts;
                HostPackage {
                    display_name: package.display_name,
                    kind: package.kind,
                    edges: package.edges,
                    meta,
                    module,
                }
            })
            .collect();
        let image = Self {
            stdlib,
            packages,
            root,
            opt,
        };
        image.check_stdlib()?;
        Ok(image)
    }

    /// The packages of the host's link, in link order.
    pub fn packages(&self) -> &[HostPackage] {
        &self.packages
    }

    /// The host program's root package.
    pub fn root(&self) -> PackageIdx {
        self.root
    }

    /// The optimization level the host program was compiled at.
    pub fn opt_level(&self) -> OptLevel {
        self.opt
    }

    /// The precompiled interface of every standard-library package, by its
    /// fixed name (raw Borsh `BcuMeta`).
    pub fn stdlib_interfaces(&self) -> &BTreeMap<String, Vec<u8>> {
        &self.stdlib
    }

    /// Find a host package by its display name.
    pub fn package_named(&self, name: &str) -> Option<PackageIdx> {
        self.packages
            .iter()
            .position(|package| package.display_name.as_str() == name)
            .map(|index| PackageIdx::new(index_u32(index)))
    }

    /// How many ids of each kind the host's link assigns. Ids at and above
    /// these counts are free for packages loaded at run time.
    pub fn id_extent(&self) -> IdExtent {
        let mut extent = IdExtent {
            packages: index_u32(self.packages.len()),
            ..IdExtent::default()
        };
        for package in &self.packages {
            let module = &package.module;
            extent.files += index_u32(module.files.len());
            extent.type_defs += index_u32(module.type_defs.local_len());
            extent.globals += index_u32(module.globals.local_len());
            extent.funcs += index_u32(module.funcs.local_len());
            extent.impl_rules += index_u32(module.impl_rules.len());
        }
        extent
    }

    /// The host packages as linker input, in link order.
    pub fn link_inputs(&self) -> Vec<MirPackageInput<'_>> {
        self.packages
            .iter()
            .map(|package| MirPackageInput {
                display_name: package.display_name.clone(),
                kind: package.kind,
                edges: package.edges.clone(),
                meta: &package.meta,
                module: &package.module,
            })
            .collect()
    }

    /// Link the host packages alone. The result equals the host program's
    /// `LinkedMirProgram` before optimization.
    ///
    /// # Errors
    ///
    /// The linker's error for an image whose packages do not bind.
    pub fn link(&self) -> Result<LinkedMirProgram, MirLinkError> {
        baml_mir_linker::link(&self.link_inputs(), self.root)
    }

    /// Serialize the image as a versioned `baml_artifact` envelope of kind
    /// `HostImage`.
    ///
    /// # Errors
    ///
    /// A package that fails to serialize.
    pub fn to_bytes(&self) -> Result<Vec<u8>, HostImageError> {
        let packages = self
            .packages
            .iter()
            .map(|package| {
                let language = match package.kind {
                    PackageKind::Language(language) => Some(language),
                    PackageKind::Ordinary => None,
                };
                let meta = match language {
                    Some(_) => None,
                    None => Some(borsh::to_vec(&package.meta).map_err(|error| {
                        malformed(format!("encode `{}`: {error}", package.display_name))
                    })?),
                };
                let module = borsh::to_vec(&package.module).map_err(|error| {
                    malformed(format!("encode `{}`: {error}", package.display_name))
                })?;
                Ok(WirePackage {
                    name: package.display_name.as_str().to_owned(),
                    language,
                    edges: package
                        .edges
                        .iter()
                        .map(|edge| (edge.name.as_str().to_owned(), edge.target.raw()))
                        .collect(),
                    meta,
                    module,
                })
            })
            .collect::<Result<Vec<_>, HostImageError>>()?;
        let wire = WireImage {
            version: IMAGE_VERSION,
            opt: self.opt,
            root: self.root.raw(),
            stdlib: self
                .stdlib
                .iter()
                .map(|(name, bytes)| (name.clone(), bytes.clone()))
                .collect(),
            packages,
        };
        Ok(baml_artifact::encode(
            baml_artifact::ArtifactKind::HostImage,
            &wire,
        )?)
    }

    /// [`Self::to_bytes`] compressed as one LZ4 frame. [`Self::from_bytes`]
    /// accepts either form.
    ///
    /// # Errors
    ///
    /// As [`Self::to_bytes`].
    pub fn to_compressed_bytes(&self) -> Result<Vec<u8>, HostImageError> {
        use std::io::Write as _;
        let bytes = self.to_bytes()?;
        let mut encoder = lz4_flex::frame::FrameEncoder::new(Vec::new());
        encoder
            .write_all(&bytes)
            .map_err(|error| HostImageError::Compression(error.to_string()))?;
        encoder
            .finish()
            .map_err(|error| HostImageError::Compression(error.to_string()))
    }

    /// Decode an image written by [`Self::to_bytes`] or
    /// [`Self::to_compressed_bytes`], and check that it is internally
    /// consistent (edges in range, every language package's interface
    /// present, every module structurally valid). It does not link the image;
    /// [`Self::link`] does.
    ///
    /// # Errors
    ///
    /// [`HostImageError`] for a truncated, foreign, corrupt, or inconsistent
    /// image.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, HostImageError> {
        let decompressed;
        let bytes = if bytes.starts_with(baml_artifact::MAGIC) {
            bytes
        } else {
            use std::io::Read as _;
            let mut out = Vec::new();
            lz4_flex::frame::FrameDecoder::new(bytes)
                .read_to_end(&mut out)
                .map_err(|error| HostImageError::Compression(error.to_string()))?;
            decompressed = out;
            &decompressed
        };
        let wire: WireImage = baml_artifact::decode(baml_artifact::ArtifactKind::HostImage, bytes)?;
        if wire.version != IMAGE_VERSION {
            return Err(HostImageError::Version {
                found: wire.version,
            });
        }
        let stdlib: BTreeMap<String, Vec<u8>> = wire.stdlib.into_iter().collect();
        let count = wire.packages.len();
        let packages = wire
            .packages
            .into_iter()
            .map(|package| {
                let kind = package
                    .language
                    .map_or(PackageKind::Ordinary, PackageKind::Language);
                let meta_bytes = match (package.language, &package.meta) {
                    (Some(language), None) => stdlib
                        .get(language.manifest_name())
                        .ok_or_else(|| {
                            malformed(format!(
                                "language package `{}` has no stdlib interface",
                                package.name
                            ))
                        })?
                        .as_slice(),
                    (None, Some(meta)) => meta.as_slice(),
                    _ => {
                        return Err(malformed(format!(
                            "package `{}` carries the wrong interface form",
                            package.name
                        )));
                    }
                };
                let meta: BcuMeta = borsh::from_slice(meta_bytes).map_err(|error| {
                    malformed(format!("decode interface of `{}`: {error}", package.name))
                })?;
                let module: BcuModule = borsh::from_slice(&package.module).map_err(|error| {
                    malformed(format!("decode module of `{}`: {error}", package.name))
                })?;
                module
                    .validate(false)
                    .map_err(|error| malformed(format!("module of `{}`: {error}", package.name)))?;
                let edges = package
                    .edges
                    .into_iter()
                    .map(|(name, target)| {
                        if target as usize >= count {
                            return Err(malformed(format!(
                                "package `{}` edge `{name}` is out of range",
                                package.name
                            )));
                        }
                        Ok(PackageEdge {
                            name: Name::new(name),
                            target: PackageIdx::new(target),
                        })
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(HostPackage {
                    display_name: Name::new(package.name),
                    kind,
                    edges,
                    meta,
                    module,
                })
            })
            .collect::<Result<Vec<_>, HostImageError>>()?;
        if wire.root as usize >= count {
            return Err(malformed("root package is out of range"));
        }
        let image = Self {
            stdlib,
            packages,
            root: PackageIdx::new(wire.root),
            opt: wire.opt,
        };
        image.check_stdlib()?;
        Ok(image)
    }

    /// Every stdlib interface decodes, and every language package of the
    /// link has the interface the stdlib map holds for it.
    fn check_stdlib(&self) -> Result<(), HostImageError> {
        // The compile database installs every standard-library package and
        // panics on a missing one, so a missing one is refused here.
        for language in LangPackage::ALL {
            if !self.stdlib.contains_key(language.manifest_name()) {
                return Err(malformed(format!(
                    "the stdlib interface of `{}` is missing",
                    language.manifest_name()
                )));
            }
        }
        for (name, bytes) in &self.stdlib {
            if LangPackage::from_manifest_name(name).is_none() {
                return Err(malformed(format!(
                    "`{name}` is not a standard-library package"
                )));
            }
            borsh::from_slice::<BcuMeta>(bytes)
                .map_err(|error| malformed(format!("decode stdlib interface `{name}`: {error}")))?;
        }
        for package in &self.packages {
            if let PackageKind::Language(language) = package.kind {
                let bytes = self.stdlib.get(language.manifest_name()).ok_or_else(|| {
                    malformed(format!(
                        "language package `{}` has no stdlib interface",
                        package.display_name
                    ))
                })?;
                let stdlib_meta = borsh::from_slice::<BcuMeta>(bytes).ok();
                if stdlib_meta.as_ref() != Some(&package.meta) {
                    return Err(malformed(format!(
                        "language package `{}` differs from the stdlib interface",
                        package.display_name
                    )));
                }
            }
        }
        Ok(())
    }
}

pub(crate) fn index_u32(index: usize) -> u32 {
    u32::try_from(index).unwrap_or(u32::MAX)
}
