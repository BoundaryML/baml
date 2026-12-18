//! What a module records cannot be observed from BAML. Nothing here runs
//! what is recorded: that needs something to place an image.

use bex2_abi::{ImageFixup, ImageTarget};
use bex2_heap_types::{ImageExtents, ImageSection, ImageTextId, ImageTypeId, TypeDesc};
use cranelift_codegen::{
    ir::{AbiParam, InstBuilder, MemFlagsData, types},
    settings::{self, Configurable},
};
use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext};

use super::*;

/// A runtime function: `baml_rt_fmod(f64, f64) -> f64`.
const IMPORTED: &str = "baml_rt_fmod";

fn imported_symbol() -> RuntimeSymbol {
    RuntimeSymbol::Function(RuntimeFunctionId::from_name(IMPORTED).unwrap())
}

fn imported_signature(module: &ScionModule) -> ir::Signature {
    let mut signature = module.make_signature();
    signature.params.push(AbiParam::new(types::F64));
    signature.params.push(AbiParam::new(types::F64));
    signature.returns.push(AbiParam::new(types::F64));
    signature
}

fn host_isa(is_pic: bool) -> OwnedTargetIsa {
    let mut flags = settings::builder();
    flags
        .set("is_pic", if is_pic { "true" } else { "false" })
        .unwrap();
    cranelift_codegen::isa::lookup(target_lexicon::Triple::host())
        .unwrap()
        .finish(settings::Flags::new(flags))
        .unwrap()
}

fn host_module() -> ScionModule {
    ScionModule::new(host_isa(false)).unwrap()
}

fn returns_i64(module: &ScionModule) -> ir::Signature {
    let mut signature = module.make_signature();
    signature.returns.push(AbiParam::new(types::I64));
    signature
}

/// Defines `function` with a body that `build` writes into one block.
#[expect(
    clippy::result_large_err,
    reason = "defining something fails with Cranelift's own error"
)]
fn define(
    module: &mut ScionModule,
    function: FuncId,
    build: impl FnOnce(&mut ScionModule, &mut FunctionBuilder<'_>),
) -> ModuleResult<()> {
    let mut ctx = module.make_context();
    ctx.func.signature = module
        .declarations()
        .get_function_decl(function)
        .signature
        .clone();
    let mut builder_ctx = FunctionBuilderContext::new();
    let mut builder = FunctionBuilder::new(&mut ctx.func, &mut builder_ctx);
    let block = builder.create_block();
    builder.switch_to_block(block);
    builder.seal_block(block);
    build(module, &mut builder);
    builder.finalize(module.target_config());
    module.define_function(function, &mut ctx)
}

fn define_i64(module: &mut ScionModule, data: DataId, value: i64) {
    let mut description = DataDescription::new();
    description.define(value.to_le_bytes().into());
    description.set_align(8);
    module.define_data(data, &description).unwrap();
}

fn returns_five(module: &mut ScionModule, function: FuncId) {
    define(module, function, |_, builder| {
        let five = builder.ins().iconst(types::I64, 5);
        builder.ins().return_(&[five]);
    })
    .unwrap();
}

struct Unit {
    module: ScionModule,
    entry: FuncId,
    counter: DataId,
}

/// A module whose `entry` calls a function of the unit, calls a runtime
/// function, reads a writable data object and a constant of the unit, and
/// returns the sum.
fn unit() -> Unit {
    let mut module = host_module();
    let signature = returns_i64(&module);

    let callee = module
        .declare_function("callee", Linkage::Local, &signature)
        .unwrap();
    let imported = module
        .declare_function(IMPORTED, Linkage::Import, &imported_signature(&module))
        .unwrap();
    let entry = module
        .declare_function("entry", Linkage::Export, &signature)
        .unwrap();
    let counter = module
        .declare_data("counter", Linkage::Local, true, false)
        .unwrap();
    let constant = module
        .declare_data("constant", Linkage::Local, false, false)
        .unwrap();

    define_i64(&mut module, counter, 7);
    define_i64(&mut module, constant, 1000);
    returns_five(&mut module, callee);
    define(&mut module, entry, |module, builder| {
        let callee = module.declare_func_in_func(callee, builder.func);
        let imported = module.declare_func_in_func(imported, builder.func);

        let call = builder.ins().call(callee, &[]);
        let mut sum = builder.inst_results(call)[0];
        let dividend = builder.ins().f64const(142.0);
        let divisor = builder.ins().f64const(100.0);
        let call = builder.ins().call(imported, &[dividend, divisor]);
        let remainder = builder.inst_results(call)[0];
        let from_runtime = builder.ins().fcvt_to_sint_sat(types::I64, remainder);
        sum = builder.ins().iadd(sum, from_runtime);
        for data in [counter, constant] {
            let data = module.declare_data_in_func(data, builder.func);
            let address = builder.ins().symbol_value(types::I64, data);
            let value = builder
                .ins()
                .load(types::I64, MemFlagsData::trusted(), address, 0);
            sum = builder.ins().iadd(sum, value);
        }
        builder.ins().return_(&[sum]);
    })
    .unwrap();

    Unit {
        module,
        entry,
        counter,
    }
}

const fn in_data(offset: u64) -> ImageAddress {
    ImageAddress {
        section: ImageSection::Data,
        offset,
    }
}

#[test]
fn only_an_imported_address_is_left_for_the_graft() {
    let Unit {
        module,
        entry,
        counter,
    } = unit();
    let finished = module.finish([]).unwrap();
    let image = &finished.scion.image.contents;

    assert!(finished.function_address(entry).is_some());
    // The call inside the unit and both data references were encoded as
    // distances. The one thing grafting writes is the imported function's
    // address, in a literal in the code.
    assert!(matches!(
        image.fixups[..],
        [ImageFixup {
            at: ImageAddress {
                section: ImageSection::Text,
                ..
            },
            value: FixupValue::Address {
                target: ImageTarget::Outside(HostSymbol::Runtime(symbol)),
                addend: 0,
            },
        }] if symbol == imported_symbol()
    ));

    assert_eq!(image.read_only, 1000i64.to_le_bytes());
    assert_eq!(image.data, 7i64.to_le_bytes());
    assert_eq!(image.zeroed, 0);
    assert_eq!(finished.data_address(counter), Some(in_data(0)));
    assert_eq!(image.own_tags, 0);
    assert_eq!(finished.scion.runtime_abi, RuntimeAbi::CURRENT);
}

#[test]
fn what_is_written_into_the_arena_is_laid_out_with_what_is_compiled() {
    let Unit {
        mut module,
        entry,
        counter,
    } = unit();
    let entry_symbol = module.function_symbol(entry).unwrap();
    let counter_symbol = module.data_symbol(counter).unwrap();
    let http = module.dependency(0, "http");
    // Asked for twice, it is one edge.
    assert_eq!(module.dependency(0, "http"), http);

    let arena = module.arena();
    let name = arena.text("pkg");
    // Two declarations that each hold the other's address.
    let package = arena.data.reserve();
    let class = arena.data.reserve();
    let ty = arena.type_desc(TypeDesc::Class {
        class: Symbol::Defined(class),
        type_args: Vec::new(),
    });
    let address = |target| FixupValue::Address { target, addend: 0 };
    arena.data.define(
        package,
        Definition {
            align: 8,
            contents: DataContents::Bytes(vec![0xaa; 48]),
            fixups: vec![
                (0, address(entry_symbol)),
                (8, address(http)),
                (16, FixupValue::String(name)),
                (24, address(Symbol::Defined(class.into()))),
                (32, address(counter_symbol)),
                (40, FixupValue::Arena),
            ],
        },
    );
    arena.data.define(
        class,
        Definition {
            align: 8,
            contents: DataContents::Bytes(vec![0xbb; 72]),
            fixups: vec![
                (0, FixupValue::OwnTag { offset: 2 }),
                (8, FixupValue::Realized(ty)),
                (64, address(Symbol::Defined(package.into()))),
            ],
        },
    );
    arena.packages.push(package);

    let finished = module.finish([]).unwrap();
    let image = &finished.scion.image.contents;
    let entry_at = finished.function_address(entry).unwrap();

    // They follow the unit's own data, in the order they were named.
    assert_eq!(finished.data_address(counter), Some(in_data(0)));
    assert_eq!(finished.address(package), Ok(in_data(8)));
    assert_eq!(finished.address(class), Ok(in_data(56)));
    assert_eq!(image.data.len(), 128);
    assert_eq!(image.data[8..56], [0xaa; 48]);
    assert_eq!(image.data[56..], [0xbb; 72]);

    let in_image = |at| FixupValue::Address {
        target: ImageTarget::Image(at),
        addend: 0,
    };
    let fixup = |at, value| ImageFixup {
        at: in_data(at),
        value,
    };
    // The first is the imported function's address, in the code.
    assert_eq!(
        image.fixups[1..],
        [
            fixup(8, in_image(entry_at)),
            fixup(
                16,
                FixupValue::Address {
                    target: ImageTarget::Outside(HostSymbol::Dependency(ImageDependencyId(0))),
                    addend: 0,
                },
            ),
            fixup(24, FixupValue::String(ImageTextId(0))),
            fixup(32, in_image(in_data(56))),
            fixup(40, in_image(in_data(0))),
            fixup(48, FixupValue::Arena),
            fixup(56, FixupValue::OwnTag { offset: 2 }),
            fixup(64, FixupValue::Realized(ImageTypeId(0))),
            fixup(120, in_image(in_data(8))),
        ]
    );
    assert_eq!(image.texts, ["pkg"]);
    assert_eq!(
        image.types,
        [TypeDesc::Class {
            class: ImageTarget::Image(in_data(56)),
            type_args: Vec::new(),
        }]
    );
    // Offsets 0 to 2.
    assert_eq!(image.own_tags, 3);
    assert_eq!(
        finished.scion.image.dependencies,
        [ImageDependency::Direct {
            package: 0,
            edge: "http".to_owned(),
        }]
    );
    assert_eq!(image.packages, [in_data(8)]);
}

#[test]
fn places_follow_the_order_of_declaration_and_zeros_end_the_data() {
    let mut module = host_module();
    let signature = returns_i64(&module);
    let first = module
        .declare_function("first", Linkage::Local, &signature)
        .unwrap();
    let second = module
        .declare_function("second", Linkage::Local, &signature)
        .unwrap();
    let table = module
        .declare_data("table", Linkage::Local, true, false)
        .unwrap();
    let counter = module
        .declare_data("counter", Linkage::Local, true, false)
        .unwrap();

    // Defined in the other order.
    define_i64(&mut module, counter, 7);
    let mut description = DataDescription::new();
    description.define_zeroinit(24);
    description.set_align(8);
    module.define_data(table, &description).unwrap();
    returns_five(&mut module, second);
    returns_five(&mut module, first);

    let finished = module.finish([]).unwrap();
    let image = &finished.scion.image.contents;
    let first = finished.function_address(first).unwrap();
    let second = finished.function_address(second).unwrap();
    assert_eq!(first.offset, 0);
    assert!(second.offset > 0);

    assert_eq!(finished.data_address(counter), Some(in_data(0)));
    assert_eq!(finished.data_address(table), Some(in_data(8)));
    assert_eq!(image.data, 7i64.to_le_bytes());
    assert_eq!(image.zeroed, 24);
    assert_eq!(
        image.extents(),
        Some(ImageExtents {
            read_only: 0,
            text: image.text.len() as u64,
            data: 32,
        })
    );
}

#[test]
fn data_goes_where_it_was_first_declared_whatever_is_declared_after() {
    let mut module = host_module();
    let constant = module
        .declare_data("constant", Linkage::Export, false, false)
        .unwrap();
    // Refused, but Cranelift has already recorded it as writable.
    assert!(
        module
            .declare_data("constant", Linkage::Export, true, false)
            .is_err()
    );
    define_i64(&mut module, constant, 7);
    let finished = module.finish([]).unwrap();
    assert_eq!(
        finished.data_address(constant),
        Some(ImageAddress {
            section: ImageSection::ReadOnly,
            offset: 0,
        })
    );
    assert_eq!(finished.scion.image.contents.read_only, 7i64.to_le_bytes());
}

#[test]
fn a_fixup_that_does_not_fit_its_definition_is_an_error() {
    let fixups_refused = |size, fixups| {
        let mut module = host_module();
        module.arena().data.push(Definition {
            align: 8,
            contents: DataContents::Zeros(size),
            fixups,
        });
        matches!(
            module.finish([]),
            Err(ScionError::Definition { error, .. })
                if matches!(*error, ScionError::FixupOutOfPlace)
        )
    };
    let tag = FixupValue::OwnTag { offset: 0 };
    assert!(!fixups_refused(16, vec![(8, FixupValue::Arena), (0, tag)]));
    // Past the end.
    assert!(fixups_refused(16, vec![(12, FixupValue::Arena)]));
    // Over each other.
    assert!(fixups_refused(16, vec![(0, FixupValue::Arena), (4, tag)]));
    // A type is wider than an address.
    assert!(fixups_refused(
        16,
        vec![(8, FixupValue::Realized(ImageTypeId(0)))]
    ));
}

#[test]
fn position_independent_code_is_refused() {
    assert!(matches!(
        ScionModule::new(host_isa(true)),
        Err(ScionError::PositionIndependent)
    ));
}

#[test]
fn what_is_declared_and_never_defined_is_an_error() {
    let mut module = host_module();
    let signature = returns_i64(&module);
    module
        .declare_function("missing", Linkage::Local, &signature)
        .unwrap();
    assert!(matches!(
        module.finish([]),
        Err(ScionError::Undefined(name)) if name == "missing"
    ));

    let mut module = host_module();
    module.arena().data.reserve();
    assert!(matches!(module.finish([]), Err(ScionError::Undefined(_))));
}

#[test]
fn an_import_the_runtime_does_not_have_is_an_error_where_it_is_used() {
    let mut module = host_module();
    let signature = returns_i64(&module);
    let unknown = module
        .declare_function("not_a_runtime_function", Linkage::Import, &signature)
        .unwrap();
    let entry = module
        .declare_function("entry", Linkage::Export, &signature)
        .unwrap();
    let error = define(&mut module, entry, |module, builder| {
        let unknown = module.declare_func_in_func(unknown, builder.func);
        let call = builder.ins().call(unknown, &[]);
        let result = builder.inst_results(call)[0];
        builder.ins().return_(&[result]);
    })
    .unwrap_err();
    let ModuleError::Backend(error) = error else {
        panic!("{error}");
    };
    assert!(matches!(
        error.downcast_ref(),
        Some(ScionError::Definition { name, error })
            if name == "entry"
                && matches!(&**error, ScionError::NotOfTheRuntime(name) if name == "not_a_runtime_function")
    ));
}

#[test]
fn an_import_cannot_be_defined_here_once_something_holds_its_address() {
    let mut module = host_module();
    let signature = imported_signature(&module);
    let imported = module
        .declare_function(IMPORTED, Linkage::Import, &signature)
        .unwrap();
    module.function_symbol(imported).unwrap();
    assert!(
        module
            .declare_function(IMPORTED, Linkage::Export, &signature)
            .is_err()
    );
}

#[test]
fn stack_maps_are_only_for_what_the_module_defines() {
    let mut module = host_module();
    let signature = imported_signature(&module);
    let imported = module
        .declare_function(IMPORTED, Linkage::Import, &signature)
        .unwrap();
    assert!(matches!(
        module.finish([(imported, Vec::new())]),
        Err(ScionError::StackMapsForUndefined(name)) if name == IMPORTED
    ));
}

#[test]
fn a_dependency_of_a_package_the_arena_does_not_have_is_an_error() {
    let mut module = host_module();
    module.dependency(0, "http");
    assert!(matches!(
        module.finish([]),
        Err(ScionError::DependencyOfNoPackage { package: 0, edge, packages: 0 }) if edge == "http"
    ));
}
