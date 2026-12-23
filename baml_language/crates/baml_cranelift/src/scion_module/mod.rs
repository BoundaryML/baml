//! A Cranelift module that records what is compiled into it as a scion
//! for the runtime to graft, where
//! [`cranelift_object::ObjectModule`] writes an object file for the system
//! linker.
//!
//! Both are a [`Module`], so the same lowering drives either one.
//! Only a package compiled at run time goes through this one. The static
//! program's code goes through the object module.
//!
//! Everything the module is given goes into one
//! [`ArenaDefinition`]: a function is a definition in its text, a data
//! object one in its constants or its data. Declarations are written into
//! the same definition directly ([`ScionModule::arena`]), and name the
//! module's functions and data by [`ScionModule::function_symbol`] and
//! [`ScionModule::data_symbol`].
//!
//! An object file leaves layout and every reference to the system linker.
//! An image has no linker after it. [`ScionModule::finish`] has the arena
//! laid out as any arena is ([`ImageLayout::lay_out`]), and what is its own in
//! that is the code: once everything has a place, every distance between
//! two places in the image is encoded into its instruction. What is left
//! for the runtime is the image's fixups.
//!
//! Code for an image is not compiled position-independent in the system
//! linker's sense (Cranelift's `is_pic`), which would route every address
//! through an offset table the linker builds. Without it, code reaches by
//! distance the functions and data the link unit defines for good (all but
//! what it declares `Preemptible`), and takes the address of anything else
//! from an 8-byte literal: one fixup.

mod code;
mod patch;
#[cfg(all(test, any(target_arch = "aarch64", target_arch = "x86_64")))]
mod tests;

use bex2_abi::{
    ArenaDefinition, ArenaImage, CRoutine, DataContents, FunctionStackMaps, HostSymbol,
    ImageAddress, ImageDependency, ImageDependencyId, ImageLayout, LayOutError, NotOfTheArena,
    RuntimeAbi, RuntimeFunctionId, RuntimeSymbol, Scion, ScionArch, ScionCode, StackMapSite,
};
use bex2_heap_types::{
    AllocationId, Definition, Fixup, FixupValue, IdIn, ImageExtents, LangPackage, Symbol, section,
};
pub use code::Code;
use cranelift_codegen::{
    binemit::Reloc,
    control::ControlPlane,
    entity::SecondaryMap,
    ir::{self, LibCall},
    isa::{OwnedTargetIsa, TargetIsa},
};
use cranelift_module::{
    DataDescription, DataId, FuncId, Init, Linkage, Module, ModuleDeclarations, ModuleError,
    ModuleReloc, ModuleRelocTarget, ModuleResult, default_libcall_names,
};
pub use patch::PatchError;
use target_lexicon::Architecture;

/// A [`Module`] that records functions and data as an arena image.
pub struct ScionModule {
    isa: OwnedTargetIsa,
    arch: ScionArch,
    declarations: ModuleDeclarations,
    arena: ArenaDefinition<Code, HostSymbol>,
    names: Names,
    dependencies: Vec<ImageDependency>,
    init_fn: Option<FuncId>,
}

/// What each function and data object the module was told of is in the
/// arena. A definable one gets its name when it is declared, so places
/// follow the order of declaration, whatever order things are defined or
/// used in.
#[derive(Default)]
struct Names {
    functions: SecondaryMap<FuncId, FunctionName>,
    /// `None` is an import. The runtime has no data that compiled code
    /// names, so it is an error to use one.
    data: SecondaryMap<DataId, Option<DataName>>,
}

#[derive(Clone, Copy, Default)]
enum FunctionName {
    /// Declared as an import and not used yet. It can still be declared
    /// again as something the module defines.
    #[default]
    Import,
    /// The module defines it.
    Defined(IdIn<section::Text>),
    /// An import that something refers to: a runtime function or foreign dependency entry.
    Imported(HostSymbol),
}

/// A data object the module defines, by where it goes.
#[derive(Clone, Copy, PartialEq, Eq)]
enum DataName {
    /// Not writable: among the constants.
    Constant(IdIn<section::ReadOnly>),
    /// In the data.
    Writable(IdIn<section::Data>),
}

impl Names {
    /// What `allocation` is called in `declarations`, to say so when
    /// something is wrong with it. A declaration written into the arena
    /// has no name of its own.
    fn name(&self, declarations: &ModuleDeclarations, allocation: AllocationId) -> String {
        let function = declarations.get_functions().find(|&(function, _)| {
            matches!(
                self.functions[function],
                FunctionName::Defined(defined) if AllocationId::from(defined) == allocation
            )
        });
        let data = (declarations.get_data_objects())
            .find(|&(data, _)| self.data[data].is_some_and(|name| name.allocation() == allocation));
        match (function, data) {
            (Some((function, declaration)), _) => declaration.linkage_name(function).into_owned(),
            (None, Some((data, declaration))) => declaration.linkage_name(data).into_owned(),
            (None, None) => format!(
                "declaration {} of the {:?} section",
                allocation.index(),
                allocation.section()
            ),
        }
    }
}

impl DataName {
    fn allocation(self) -> AllocationId {
        match self {
            Self::Constant(allocation) => allocation.into(),
            Self::Writable(allocation) => allocation.into(),
        }
    }
}

impl ScionModule {
    /// A module with nothing in it, for the target `isa` compiles for.
    pub fn new(isa: OwnedTargetIsa) -> Result<Self, ScionError> {
        let arch = match isa.triple().architecture {
            Architecture::Aarch64(_) => ScionArch::Aarch64,
            Architecture::X86_64 => ScionArch::X86_64,
            other => return Err(ScionError::UnsupportedArchitecture(other)),
        };
        if isa.flags().is_pic() {
            return Err(ScionError::PositionIndependent);
        }
        Ok(Self {
            isa,
            arch,
            declarations: ModuleDeclarations::default(),
            arena: ArenaDefinition::default(),
            names: Names::default(),
            dependencies: Vec::new(),
            init_fn: None,
        })
    }

    /// Declares an external function backed by a [`HostSymbol`] (e.g., a
    /// mounted dependency's `FunctionEntry` or `ClassMethodEntry`).
    #[allow(clippy::result_large_err)]
    pub fn declare_external_function(
        &mut self,
        name: &str,
        signature: &ir::Signature,
        host_symbol: HostSymbol,
    ) -> ModuleResult<FuncId> {
        let function = self.declare_function(name, Linkage::Import, signature)?;
        match self.names.functions[function] {
            FunctionName::Import => {
                self.names.functions[function] = FunctionName::Imported(host_symbol);
            }
            FunctionName::Imported(existing) if existing == host_symbol => {}
            FunctionName::Defined(_) | FunctionName::Imported(_) => {
                return Err(ScionError::DefinedAfterUse(name.to_owned()).into_module_error());
            }
        }
        Ok(function)
    }

    /// Marks `function` as the scion's `$init` entry point to execute when the
    /// grafted package is initialized.
    pub fn set_init_fn(&mut self, function: FuncId) {
        self.init_fn = Some(function);
    }

    /// Replaces the scion's [`ImageDependency`] table (for callers that already
    /// assigned `ImageDependencyId`s, e.g. `baml_native_plan::scion_plan::DynamicPackagePlan`).
    pub fn set_dependencies(&mut self, dependencies: Vec<ImageDependency>) {
        self.dependencies = dependencies;
    }

    /// Registers an already-defined `ReadOnly` arena allocation as a local
    /// Cranelift [`DataId`] so compiled code can take its address directly.
    #[allow(clippy::result_large_err)]
    pub fn register_ro_data(
        &mut self,
        name: &str,
        id: IdIn<section::ReadOnly>,
    ) -> ModuleResult<DataId> {
        let (data, _) = self
            .declarations
            .declare_data(name, Linkage::Local, false, false)?;
        self.names.data[data] = Some(DataName::Constant(id));
        Ok(data)
    }

    /// Registers an already-defined `Data` arena allocation (a baked declaration
    /// object or graft-time patch slot) as a local Cranelift [`DataId`].
    #[allow(clippy::result_large_err)]
    pub fn register_rw_data(
        &mut self,
        name: &str,
        id: IdIn<section::Data>,
    ) -> ModuleResult<DataId> {
        let (data, _) = self
            .declarations
            .declare_data(name, Linkage::Local, true, false)?;
        self.names.data[data] = Some(DataName::Writable(id));
        Ok(data)
    }

    /// The arena the module's functions and data go into, to write
    /// declarations into.
    pub fn arena(&mut self) -> &mut ArenaDefinition<Code, HostSymbol> {
        &mut self.arena
    }

    /// What a definition calls `function` to hold its address.
    pub fn function_symbol(&mut self, function: FuncId) -> Result<Symbol<HostSymbol>, ScionError> {
        let symbol = match self.names.functions[function] {
            FunctionName::Defined(allocation) => return Ok(Symbol::Defined(allocation.into())),
            FunctionName::Imported(symbol) => symbol,
            FunctionName::Import => {
                let name = self
                    .declarations
                    .get_function_decl(function)
                    .linkage_name(function);
                let Some(runtime) = RuntimeFunctionId::from_name(&name) else {
                    return Err(ScionError::NotOfTheRuntime(name.into_owned()));
                };
                let symbol = HostSymbol::Runtime(RuntimeSymbol::Function(runtime));
                self.names.functions[function] = FunctionName::Imported(symbol);
                symbol
            }
        };
        Ok(Symbol::External(symbol))
    }

    /// What a definition calls `data` to hold its address.
    pub fn data_symbol(&self, data: DataId) -> Result<Symbol<HostSymbol>, ScionError> {
        match self.names.data[data] {
            Some(name) => Ok(Symbol::Defined(name.allocation())),
            None => Err(ScionError::NotOfTheRuntime(
                self.declarations
                    .get_data_decl(data)
                    .linkage_name(data)
                    .into_owned(),
            )),
        }
    }

    /// Registers (or deduplicates) an [`ImageDependency`] and returns its ID.
    pub fn add_dependency(&mut self, dep: ImageDependency) -> ImageDependencyId {
        let row = self
            .dependencies
            .iter()
            .position(|existing| existing == &dep)
            .unwrap_or_else(|| {
                self.dependencies.push(dep);
                self.dependencies.len() - 1
            });
        let row = u32::try_from(row)
            .unwrap_or_else(|_| unreachable!("an image has fewer than 2^32 dependencies"));
        ImageDependencyId(row)
    }

    /// What a definition calls the package at the other end of the edge
    /// that the `package`th of the arena's packages calls `edge`, which is
    /// a package that is not in the arena.
    pub fn dependency(&mut self, package: u32, edge: &str) -> Symbol<HostSymbol> {
        let id = self.add_dependency(ImageDependency::Direct {
            package,
            edge: edge.to_owned(),
        });
        Symbol::External(HostSymbol::Dependency(id))
    }

    /// Registers a transitive dependency reached by walking `edge` out of `parent`.
    pub fn transitive_dependency(
        &mut self,
        parent: ImageDependencyId,
        edge: &str,
    ) -> ImageDependencyId {
        self.add_dependency(ImageDependency::Transitive {
            parent,
            edge: edge.to_owned(),
        })
    }

    /// Registers a built-in language package dependency (`baml`, `reflect`, etc.).
    pub fn language_dependency(&mut self, lang: LangPackage) -> ImageDependencyId {
        self.add_dependency(ImageDependency::Language(lang))
    }

    /// Builds a scion from everything that was defined.
    ///
    /// `stack_maps` gives, for each function that has any, where it holds
    /// collector-visible values at each call.
    pub fn finish(
        self,
        stack_maps: impl IntoIterator<Item = (FuncId, Vec<StackMapSite>)>,
    ) -> Result<FinishedScion, ScionError> {
        let packages = self.arena.packages.len();
        if let Some((index, parent)) =
            self.dependencies
                .iter()
                .enumerate()
                .find_map(|(index, row)| match row {
                    ImageDependency::Transitive { parent, .. }
                        if usize::try_from(parent.0).map_or(true, |p| p >= index) =>
                    {
                        Some((index, parent.0))
                    }
                    _ => None,
                })
        {
            return Err(ScionError::DependencyNotEarlier { index, parent });
        }
        if let Some((package, edge)) = self.dependencies.iter().find_map(|row| match row {
            ImageDependency::Direct { package, edge }
                if usize::try_from(*package).is_ok_and(|p| p >= packages) =>
            {
                Some((*package, edge.clone()))
            }
            _ => None,
        }) {
            return Err(ScionError::DependencyOfNoPackage {
                package,
                edge,
                packages,
            });
        }
        let (laid_out, layout) = ImageLayout::lay_out(self.arena).map_err(|error| {
            let (allocation, error) = match error {
                LayOutError::TooLarge => return ScionError::TooLarge,
                LayOutError::Undefined(allocation) => {
                    return ScionError::Undefined(self.names.name(&self.declarations, allocation));
                }
                LayOutError::Alignment { allocation, align } => {
                    (allocation, ScionError::Alignment(align as u64))
                }
                LayOutError::FixupOutOfPlace(allocation) => {
                    (allocation, ScionError::FixupOutOfPlace)
                }
                LayOutError::Code { function, error } => (function.into(), error),
                LayOutError::NotOfTheArena(error) => return error.into(),
            };
            error.in_definition(self.names.name(&self.declarations, allocation))
        })?;
        let stack_maps = stack_maps
            .into_iter()
            .map(|(function, sites)| match self.names.functions[function] {
                FunctionName::Defined(allocation) => Ok(FunctionStackMaps {
                    function: layout.address(allocation)?.offset,
                    sites,
                }),
                FunctionName::Import | FunctionName::Imported(_) => {
                    let declaration = self.declarations.get_function_decl(function);
                    Err(ScionError::StackMapsForUndefined(
                        declaration.linkage_name(function).into_owned(),
                    ))
                }
            })
            .collect::<Result<_, _>>()?;
        let own_globals = laid_out
            .fixups
            .iter()
            .filter_map(|fixup| match fixup.value {
                FixupValue::OwnGlobal { offset } => Some(offset),
                _ => None,
            })
            .max()
            .map_or(Some(0), |largest| largest.checked_add(1))
            .ok_or(ScionError::TooLarge)?;
        let init_fn = match self.init_fn {
            Some(func) => match self.names.functions[func] {
                FunctionName::Defined(allocation) => Some(layout.address(allocation)?),
                FunctionName::Import | FunctionName::Imported(_) => {
                    let declaration = self.declarations.get_function_decl(func);
                    return Err(ScionError::Undefined(
                        declaration.linkage_name(func).into_owned(),
                    ));
                }
            },
            None => None,
        };
        let scion = Scion {
            image: ArenaImage {
                contents: laid_out,
                dependencies: self.dependencies,
            },
            runtime_abi: RuntimeAbi::CURRENT,
            own_globals,
            init_fn,
            interface_meta: Vec::new(),
            diagnostics: Vec::new(),
            code: ScionCode::Native {
                arch: self.arch,
                stack_maps,
            },
        };
        Ok(FinishedScion {
            scion,
            layout,
            names: self.names,
        })
    }

    /// What a relocation refers to, and how far past its start.
    fn reloc_target(
        &mut self,
        target: &ModuleRelocTarget,
    ) -> Result<(Symbol<HostSymbol>, i64), ScionError> {
        match *target {
            ModuleRelocTarget::User {
                namespace: 0,
                index,
            } => Ok((self.function_symbol(FuncId::from_u32(index))?, 0)),
            ModuleRelocTarget::User {
                namespace: 1,
                index,
            } => Ok((self.data_symbol(DataId::from_u32(index))?, 0)),
            ModuleRelocTarget::FunctionOffset(function, offset) => {
                Ok((self.function_symbol(function)?, i64::from(offset)))
            }
            // One of the code generator's own calls is always to the
            // runtime, and is never declared.
            ModuleRelocTarget::LibCall(libcall) => match c_routine(libcall) {
                Some(routine) => Ok((
                    Symbol::External(HostSymbol::Runtime(RuntimeSymbol::CRoutine(routine))),
                    0,
                )),
                None => Err(ScionError::NotOfTheRuntime(default_libcall_names()(
                    libcall,
                ))),
            },
            ModuleRelocTarget::User { .. } | ModuleRelocTarget::KnownSymbol(_) => {
                Err(ScionError::NoAddress(target.to_string()))
            }
        }
    }

    /// What a relocation refers to, with all of its addend.
    fn reference(&mut self, reloc: &ModuleReloc) -> Result<(Symbol<HostSymbol>, i64), ScionError> {
        let (target, past) = self.reloc_target(&reloc.name)?;
        Ok((target, reloc.addend.wrapping_add(past)))
    }

    /// The address a relocation asks for, as the fixup a definition holds
    /// for it.
    fn address(&mut self, reloc: &ModuleReloc) -> Result<(usize, Fixup<HostSymbol>), ScionError> {
        let (target, addend) = self.reference(reloc)?;
        Ok((
            reloc.offset as usize,
            FixupValue::Address { target, addend },
        ))
    }

    /// Puts a data object in the arena, at the `place` it was given when
    /// it was declared.
    fn data(&mut self, place: DataName, data: &DataDescription) -> Result<(), ScionError> {
        if data.custom_section.is_some() {
            return Err(ScionError::CustomSection);
        }
        let align = image_align(data.align.unwrap_or(1).max(self.isa.symbol_alignment()))?;
        // An image is for a 64-bit target: an address is 8 bytes.
        let fixups = data
            .all_relocs(Reloc::Abs8)
            .map(|reloc| self.address(&reloc))
            .collect::<Result<Vec<_>, _>>()?;
        match place {
            DataName::Constant(allocation) => {
                let contents = match &data.init {
                    Init::Uninitialized => return Err(ScionError::Uninitialized),
                    Init::Bytes { contents } => contents.to_vec(),
                    // A constant is in the image whatever it holds.
                    Init::Zeros { size } => vec![0; *size],
                };
                self.arena.read_only.define(
                    allocation,
                    Definition {
                        align,
                        contents,
                        fixups,
                    },
                );
            }
            DataName::Writable(allocation) => {
                let contents = match &data.init {
                    Init::Uninitialized => return Err(ScionError::Uninitialized),
                    Init::Bytes { contents } => DataContents::Bytes(contents.to_vec()),
                    Init::Zeros { size } => DataContents::Zeros(*size),
                };
                self.arena.data.define(
                    allocation,
                    Definition {
                        align,
                        contents,
                        fixups,
                    },
                );
            }
        }
        Ok(())
    }

    /// A function as the arena holds it. A relocation is either an address
    /// the function holds, which is a fixup like any definition's, or a
    /// distance an instruction encodes, which is the code's own.
    fn function(
        &mut self,
        alignment: u64,
        bytes: &[u8],
        relocs: &[ModuleReloc],
    ) -> Result<Definition<Code, HostSymbol>, ScionError> {
        let mut code = Code::new(bytes);
        let mut fixups = Vec::new();
        for reloc in relocs {
            if reloc.kind == Reloc::Abs8 {
                fixups.push(self.address(reloc)?);
            } else {
                let (target, addend) = self.reference(reloc)?;
                code.distance(reloc.kind, reloc.offset, target, addend)?;
            }
        }
        Ok(Definition {
            align: image_align(alignment.max(self.isa.symbol_alignment()))?,
            contents: code,
            fixups,
        })
    }
}

impl Module for ScionModule {
    fn isa(&self) -> &dyn TargetIsa {
        &*self.isa
    }

    fn declarations(&self) -> &ModuleDeclarations {
        &self.declarations
    }

    fn declare_function(
        &mut self,
        name: &str,
        linkage: Linkage,
        signature: &ir::Signature,
    ) -> ModuleResult<FuncId> {
        let (function, linkage) = self
            .declarations
            .declare_function(name, linkage, signature)?;
        self.declared_function(function, linkage)?;
        Ok(function)
    }

    fn declare_anonymous_function(&mut self, signature: &ir::Signature) -> ModuleResult<FuncId> {
        let function = self.declarations.declare_anonymous_function(signature)?;
        let linkage = self.declarations.get_function_decl(function).linkage;
        self.declared_function(function, linkage)?;
        Ok(function)
    }

    fn declare_data(
        &mut self,
        name: &str,
        linkage: Linkage,
        writable: bool,
        tls: bool,
    ) -> ModuleResult<DataId> {
        let (data, linkage) = self
            .declarations
            .declare_data(name, linkage, writable, tls)?;
        self.declared_data(data, linkage)?;
        Ok(data)
    }

    fn declare_anonymous_data(&mut self, writable: bool, tls: bool) -> ModuleResult<DataId> {
        let data = self.declarations.declare_anonymous_data(writable, tls)?;
        let linkage = self.declarations.get_data_decl(data).linkage;
        self.declared_data(data, linkage)?;
        Ok(data)
    }

    fn define_function_with_control_plane(
        &mut self,
        func: FuncId,
        ctx: &mut cranelift_codegen::Context,
        ctrl_plane: &mut ControlPlane,
    ) -> ModuleResult<()> {
        ctx.compile(self.isa(), ctrl_plane)?;
        let compiled = ctx
            .compiled_code()
            .unwrap_or_else(|| unreachable!("a context that compiled holds its code"));
        let alignment = u64::from(compiled.buffer.min_alignment);
        let relocs: Vec<ModuleReloc> = compiled
            .buffer
            .relocs()
            .iter()
            .map(|reloc| ModuleReloc::from_mach_reloc(reloc, &ctx.func, func))
            .collect();
        self.define_function_bytes(func, alignment, compiled.buffer.data(), &relocs)
    }

    fn define_function_bytes(
        &mut self,
        func_id: FuncId,
        alignment: u64,
        bytes: &[u8],
        relocs: &[ModuleReloc],
    ) -> ModuleResult<()> {
        let name = self
            .declarations
            .get_function_decl(func_id)
            .linkage_name(func_id)
            .into_owned();
        let FunctionName::Defined(allocation) = self.names.functions[func_id] else {
            return Err(ModuleError::InvalidImportDefinition(name));
        };
        if self.arena.text.is_defined(allocation) {
            return Err(ModuleError::DuplicateDefinition(name));
        }
        let definition = self
            .function(alignment, bytes, relocs)
            .map_err(|error| error.in_definition(name).into_module_error())?;
        self.arena.text.define(allocation, definition);
        Ok(())
    }

    fn define_data(&mut self, data_id: DataId, data: &DataDescription) -> ModuleResult<()> {
        let declaration = self.declarations.get_data_decl(data_id);
        let name = declaration.linkage_name(data_id).into_owned();
        let tls = declaration.tls;
        let Some(place) = self.names.data[data_id] else {
            return Err(ModuleError::InvalidImportDefinition(name));
        };
        let defined = match place {
            DataName::Constant(allocation) => self.arena.read_only.is_defined(allocation),
            DataName::Writable(allocation) => self.arena.data.is_defined(allocation),
        };
        if defined {
            return Err(ModuleError::DuplicateDefinition(name));
        }
        let defined = if tls {
            Err(ScionError::ThreadLocal)
        } else {
            self.data(place, data)
        };
        defined.map_err(|error| error.in_definition(name).into_module_error())
    }
}

#[expect(
    clippy::result_large_err,
    reason = "declaring something fails with Cranelift's own error, which `Module` returns"
)]
impl ScionModule {
    /// Gives `function` its name in the arena once it is known that the
    /// module defines it.
    fn declared_function(&mut self, function: FuncId, linkage: Linkage) -> ModuleResult<()> {
        match (self.names.functions[function], linkage.is_definable()) {
            (FunctionName::Import, true) => {
                self.names.functions[function] = FunctionName::Defined(self.arena.text.reserve());
            }
            (FunctionName::Import | FunctionName::Imported(_), false)
            | (FunctionName::Defined(_), _) => {}
            // What already refers to it holds the address of the runtime's
            // function of that name.
            (FunctionName::Imported(_), true) => {
                let name = self
                    .declarations
                    .get_function_decl(function)
                    .linkage_name(function);
                return Err(ScionError::DefinedAfterUse(name.into_owned()).into_module_error());
            }
        }
        Ok(())
    }

    /// Gives `data` its name in the arena once it is known that the module
    /// defines it.
    fn declared_data(&mut self, data: DataId, linkage: Linkage) -> ModuleResult<()> {
        let declaration = self.declarations.get_data_decl(data);
        match (self.names.data[data], declaration.writable) {
            (None, _) if !linkage.is_definable() => {}
            (None, false) => {
                self.names.data[data] = Some(DataName::Constant(self.arena.read_only.reserve()));
            }
            (None, true) => {
                self.names.data[data] = Some(DataName::Writable(self.arena.data.reserve()));
            }
            // What is writable stays so, whatever it is declared as again.
            (Some(DataName::Constant(_)), false) | (Some(DataName::Writable(_)), _) => {}
            // What already refers to it holds an address among the
            // constants.
            (Some(DataName::Constant(_)), true) => {
                let name = declaration.linkage_name(data).into_owned();
                return Err(ScionError::WritableAfterDeclared(name).into_module_error());
            }
        }
        Ok(())
    }
}

/// What [`ScionModule::finish`] makes: the scion, and where each thing
/// that was defined went in its image.
pub struct FinishedScion {
    pub scion: Scion,
    layout: ImageLayout,
    names: Names,
}

impl FinishedScion {
    /// Where a function is in the image, or `None` if the module only
    /// imports it.
    pub fn function_address(&self, function: FuncId) -> Option<ImageAddress> {
        match self.names.functions[function] {
            FunctionName::Defined(allocation) => Some(self.own(allocation)),
            FunctionName::Import | FunctionName::Imported(_) => None,
        }
    }

    /// Where a data object is in the image, or `None` if the module only
    /// imports it.
    pub fn data_address(&self, data: DataId) -> Option<ImageAddress> {
        self.names.data[data].map(|name| self.own(name.allocation()))
    }

    /// Where something written into the module's arena is in the image.
    pub fn address(
        &self,
        allocation: impl Into<AllocationId>,
    ) -> Result<ImageAddress, NotOfTheArena> {
        self.layout.address(allocation)
    }

    /// Where something the module named for itself is.
    fn own(&self, allocation: impl Into<AllocationId>) -> ImageAddress {
        (self.layout.address(allocation))
            .unwrap_or_else(|_| unreachable!("the module's arena gave the name"))
    }
}

/// `bytes` as the alignment of a definition. Laying the arena out checks
/// that it is one something in an image can have.
fn image_align(bytes: u64) -> Result<usize, ScionError> {
    usize::try_from(bytes).map_err(|_| ScionError::Alignment(bytes))
}

/// The C library routine one of the code generator's own calls is to.
const fn c_routine(libcall: LibCall) -> Option<CRoutine> {
    Some(match libcall {
        LibCall::Memcmp => CRoutine::Memcmp,
        LibCall::Memcpy => CRoutine::Memcpy,
        LibCall::Memmove => CRoutine::Memmove,
        LibCall::Memset => CRoutine::Memset,
        LibCall::CeilF64 => CRoutine::Ceil,
        LibCall::CeilF32 => CRoutine::Ceilf,
        LibCall::FloorF64 => CRoutine::Floor,
        LibCall::FloorF32 => CRoutine::Floorf,
        LibCall::FmaF64 => CRoutine::Fma,
        LibCall::FmaF32 => CRoutine::Fmaf,
        LibCall::NearestF64 => CRoutine::Nearbyint,
        LibCall::NearestF32 => CRoutine::Nearbyintf,
        LibCall::TruncF64 => CRoutine::Trunc,
        LibCall::TruncF32 => CRoutine::Truncf,
        // Not for a scion's code: its functions probe the stack inline if
        // they do at all, it has no thread-local data, and it uses no
        // vector shuffles.
        LibCall::Probestack
        | LibCall::ElfTlsGetAddr
        | LibCall::ElfTlsGetOffset
        | LibCall::X86Pshufb => return None,
    })
}

impl ScionError {
    /// This, as what is wrong with the definition called `name`.
    fn in_definition(self, name: String) -> Self {
        Self::Definition {
            name,
            error: Box::new(self),
        }
    }

    /// This, as the error a [`Module`]'s own methods fail with.
    fn into_module_error(self) -> ModuleError {
        ModuleError::Backend(self.into())
    }
}

/// Why a scion could not be made.
#[derive(Debug, thiserror::Error)]
pub enum ScionError {
    #[error("a scion cannot be made for the `{0}` architecture")]
    UnsupportedArchitecture(Architecture),
    #[error("code for a scion must not be compiled with `is_pic`")]
    PositionIndependent,
    #[error("`{name}` cannot go in an arena image: {error}")]
    Definition {
        name: String,
        error: Box<ScionError>,
    },
    #[error(
        "its alignment of {0} is not a power of two of at most {max}",
        max = ImageExtents::MAX_ALIGN
    )]
    Alignment(u64),
    #[error("it has a {0:?} relocation, which an arena image has no form for")]
    Relocation(Reloc),
    #[error("it refers to {0}, which an arena image has no address for")]
    NoAddress(String),
    #[error(
        "it reaches something outside the image by distance, and only something in the image is at a known distance"
    )]
    DistanceOutsideImage,
    #[error("it was given no contents")]
    Uninitialized,
    #[error("it is thread-local")]
    ThreadLocal,
    #[error("it asks for a section of its own")]
    CustomSection,
    #[error("a fixup in it runs past its end or overlaps another")]
    FixupOutOfPlace,
    #[error("a reference in it cannot be encoded: {0}")]
    Patch(PatchError),
    #[error("`{0}` was declared but never defined")]
    Undefined(String),
    #[error("`{0}` is imported, but the runtime has nothing by that name for compiled code")]
    NotOfTheRuntime(String),
    #[error("`{0}` was used as an import of the runtime's and then declared as defined here")]
    DefinedAfterUse(String),
    #[error("`{0}` was declared as a constant and then as writable")]
    WritableAfterDeclared(String),
    #[error("stack maps were given for `{0}`, which the module does not define")]
    StackMapsForUndefined(String),
    #[error("what was defined is too large for an arena image")]
    TooLarge,
    #[error(transparent)]
    NotOfTheArena(#[from] NotOfTheArena),
    #[error(
        "the edge `{edge}` was asked for of package {package}, and the arena has {packages} packages"
    )]
    DependencyOfNoPackage {
        package: u32,
        edge: String,
        packages: usize,
    },
    #[error(
        "transitive dependency row {index} refers to parent {parent}, which is not earlier in the dependency table"
    )]
    DependencyNotEarlier { index: usize, parent: u32 },
}
