//! Go SDK test codegen.
//!
//! Stages the shared fixture corpus — whose supported behavior mirrors the
//! Python pydantic2 tests, plus an `unsupported_only` package proving deferred
//! symbols leave valid Go behind — and one synthetic `package_edges` fixture
//! for Go-specific cross-package import collisions. `package_edges` has no
//! `baml_src`: it is built from a hand-constructed [`SymbolPool`] below,
//! because the collisions it exercises are not expressible in BAML source.

use std::{env, path::Path};

use baml_base::{Literal, Name as BaseName};
use baml_sdkgen_types::{
    CallableParam, Class, ClassProperty, CodegenFunctionParamMode, DefaultLiteral, Enum,
    EnumVariant, Function, FunctionArgument, FunctionArgumentDefault, Name, NamingConvention,
    Origin, Symbol, SymbolPool, Ty, TypeAlias,
};
use sdk_test_harness_runner::fixtures;

use crate::{CodegenCtx, Overlay, load_fixture, write_codegen_output};

const RUNTIME_GO_SUM: &str = include_str!("../../../sdks/go/baml_go/go.sum");
const NATIVE_RUNTIME_GO_SUM: &str = include_str!("../../../sdks/go/baml_go/bamllib/go.sum");

/// The full fixture is also generated with `backend = "native"` into
/// `generated/native_sdk/`, inside the same Go module, so the fixture's
/// `go test ./...` and its `native_vet` test compile it. No library is
/// needed for that; it proves the native output builds for every fixture.
const NATIVE_PACKAGE: &str = "native_sdk";

fn ty_string() -> Ty {
    Ty::String
}

fn ty_int() -> Ty {
    Ty::Int
}

fn ty_bool() -> Ty {
    Ty::Bool
}

fn ty_enum(name: Name) -> Ty {
    Ty::Enum(name)
}

fn ty_class(name: Name, arguments: Vec<Ty>) -> Ty {
    Ty::Class(name, arguments.into())
}

fn ty_alias(name: Name) -> Ty {
    Ty::TypeAlias(name)
}

fn ty_union(members: Vec<Ty>) -> Ty {
    Ty::Union(members.into())
}

fn ty_callable(params: Vec<Ty>, ret: Ty) -> Ty {
    Ty::Function {
        params: params
            .into_iter()
            .map(|ty| CallableParam {
                name: None,
                ty,
                mode: CodegenFunctionParamMode::Required,
            })
            .collect(),
        ret: Box::new(ret),
        throws: Box::new(Ty::Never),
    }
}

/// Generate every Go fixture SDK. Called by the `go` subcommand of the
/// `sdk_test_codegen` binary, which `crates/go/setup.sh` runs before
/// `go mod tidy`.
///
/// Codegen failures abort rather than being recorded: this only runs when
/// someone is running the Go suite, so a panic here should stop the setup
/// script outright instead of surfacing later as a separate test.
pub fn run_all(ctx: &CodegenCtx) {
    let fixtures = fixtures::checked_shared(&ctx.fixtures_root);

    for fixture in fixtures {
        let loaded = load_fixture(&ctx.fixtures_root, fixture);
        let output = sdkgen_go::to_source_code_with_bytecode(
            &loaded.pool,
            &loaded.baml_bytecode,
            NamingConvention::Language,
            "baml.local/sdk/baml_sdk",
        );
        stage_output(&ctx.crate_dir, fixture, output);
        stage_native_sdk(&ctx.crate_dir, fixture, &loaded.pool, &loaded.baml_bytecode);
        if *fixture == RENAMED_FIXTURE {
            stage_renamed_sdk(&ctx.crate_dir, &loaded.pool, &loaded.baml_bytecode);
        }
    }
    stage_package_edges(&ctx.crate_dir);
    stage_native_edges(&ctx.crate_dir);
}

/// This fixture is also generated a second time with `package_name` set,
/// beside its `baml_sdk/`, so `go test ./...` compiles a renamed SDK and the
/// fixture's `package_name_test.go` consumes it.
const RENAMED_FIXTURE: &str = "docstrings_etc";
const RENAMED_PACKAGE: &str = "docs_sdk";

fn stage_renamed_sdk(crate_dir: &Path, pool: &SymbolPool, baml_bytecode: &[u8]) {
    let sdk_import_path = format!("baml.local/sdk/{RENAMED_PACKAGE}");
    let output = sdkgen_go::try_to_source_code_with_bytecode_and_options(
        pool,
        baml_bytecode,
        &sdkgen_go::GoGenOptions {
            naming_convention: NamingConvention::Language,
            sdk_import_path: &sdk_import_path,
            package_name: RENAMED_PACKAGE,
            max_typed_union_arity: sdkgen_go::DEFAULT_MAX_TYPED_UNION_ARITY,
        },
    )
    .unwrap_or_else(|error| panic!("fixture `{RENAMED_FIXTURE}`: {error}"));
    write_codegen_output(
        &crate_dir
            .join(RENAMED_FIXTURE)
            .join("generated")
            .join(RENAMED_PACKAGE),
        output.files,
        RENAMED_FIXTURE,
    );
}

fn stage_native_sdk(crate_dir: &Path, fixture: &str, pool: &SymbolPool, baml_bytecode: &[u8]) {
    let sdk_import_path = format!("baml.local/sdk/{NATIVE_PACKAGE}");
    let output = sdkgen_go::try_to_source_code_with_backend(
        pool,
        baml_bytecode,
        None,
        &sdkgen_go::GoGenOptions {
            naming_convention: NamingConvention::Language,
            sdk_import_path: &sdk_import_path,
            package_name: NATIVE_PACKAGE,
            max_typed_union_arity: sdkgen_go::DEFAULT_MAX_TYPED_UNION_ARITY,
        },
        sdkgen_go::Backend::Native,
        None,
    )
    .unwrap_or_else(|error| panic!("fixture `{fixture}` (native): {error}"));
    write_codegen_output(
        &crate_dir
            .join(fixture)
            .join("generated")
            .join(NATIVE_PACKAGE),
        output.files,
        fixture,
    );
}

fn stage_output(crate_dir: &Path, fixture: &str, output: sdkgen_go::Generated) {
    // Skipped symbols are expected while Go's type coverage grows (stdlib
    // pools alone skip hundreds), so summarize like the Rust harness does.
    if !output.warnings.is_empty() {
        eprintln!(
            "warning: sdkgen_go skipped {} unsupported symbol(s) in fixture `{fixture}`",
            output.warnings.len()
        );
        // The same debugging switch the Rust harness reads.
        #[allow(clippy::disallowed_methods)]
        let list_reasons = env::var_os("SDKGEN_SKIP_REASONS").is_some();
        if list_reasons {
            for warning in &output.warnings {
                eprintln!("  skip {}: {}", warning.fqn, warning.reason);
            }
        }
    }
    let fixture_root = crate_dir.join(fixture);
    let customizable = fixture_root.join("customizable");
    let generated = fixture_root.join("generated");
    let sdk = generated.join("baml_sdk");
    write_codegen_output(&sdk, output.files, fixture);

    let mut overlay = Overlay::new(&fixture_root);
    // Copied (not symlinked): Go resolves modules by path, and a symlink out of
    // the module root confuses the toolchain.
    overlay.copy_tree(&customizable, "");
    overlay.file(
        "go.mod",
        "module baml.local/sdk\n\ngo 1.25.0\n\nrequire (\n\tgithub.com/boundaryml/baml-go v0.0.0\n\tgithub.com/boundaryml/baml-go/bamllib v0.0.0\n)\n\nrequire (\n\tgithub.com/ebitengine/purego v0.11.3 // indirect\n\tgoogle.golang.org/protobuf v1.36.6 // indirect\n)\n\nreplace github.com/boundaryml/baml-go => ../../../../../sdks/go/baml_go\n\nreplace github.com/boundaryml/baml-go/bamllib => ../../../../../sdks/go/baml_go/bamllib\n",
    );
    overlay.file("go.sum", format!("{RUNTIME_GO_SUM}{NATIVE_RUNTIME_GO_SUM}"));
    overlay.install();
}

fn stage_package_edges(crate_dir: &Path) {
    let context = Name::new(BaseName::new("context"), vec![], BaseName::new("Thing"));
    let dashed = Name::new(BaseName::new("foo-bar"), vec![], BaseName::new("Thing"));
    let snake = Name::new(BaseName::new("foo_bar"), vec![], BaseName::new("Thing"));
    let models = Name::new(BaseName::new("models"), vec![], BaseName::new("Thing"));
    let status = Name::new(BaseName::new("models"), vec![], BaseName::new("Status"));
    let status_alias = Name::new(
        BaseName::new("models"),
        vec![],
        BaseName::new("StatusAlias"),
    );
    let thing_alias = Name::new(BaseName::new("models"), vec![], BaseName::new("ThingAlias"));
    let holder = Name::new(BaseName::new("user"), vec![], BaseName::new("Holder"));
    let envelope = Name::new(BaseName::new("user"), vec![], BaseName::new("Envelope"));
    let enum_holder = Name::new(BaseName::new("user"), vec![], BaseName::new("EnumHolder"));
    let round_trip = Name::new(
        BaseName::new("user"),
        vec![],
        BaseName::new("round_trip_context_thing"),
    );
    let shadowed_package = Name::new(
        BaseName::new("user"),
        vec![],
        BaseName::new("round_trip_models_thing"),
    );
    let nested_packages = Name::new(
        BaseName::new("user"),
        vec![],
        BaseName::new("round_trip_envelope"),
    );
    let enum_round_trip = Name::new(
        BaseName::new("user"),
        vec![],
        BaseName::new("round_trip_enum_holder"),
    );
    let status_alias_round_trip = Name::new(
        BaseName::new("user"),
        vec![],
        BaseName::new("round_trip_status_alias"),
    );
    let thing_alias_round_trip = Name::new(
        BaseName::new("user"),
        vec![],
        BaseName::new("round_trip_thing_alias"),
    );
    let union_callback = Name::new(
        BaseName::new("user"),
        vec![],
        BaseName::new("call_cross_package_union_callback"),
    );
    let defaulted_extract = Name::new(
        BaseName::new("user"),
        vec![],
        BaseName::new("defaulted_extract"),
    );
    let defaulted_extract_spec = Name::new(
        BaseName::new("user"),
        vec![],
        BaseName::new("defaulted_extract@spec"),
    );
    let defaulted_extract_stream = Name::new(
        BaseName::new("user"),
        vec![],
        BaseName::new("defaulted_extract@stream"),
    );
    let static_factory = Name::new(
        BaseName::new("user"),
        vec![],
        BaseName::new("StaticFactory"),
    );
    let session = Name::new(BaseName::new("reflect"), vec![], BaseName::new("Session"));
    let round_trip_session = Name::new(
        BaseName::new("user"),
        vec![],
        BaseName::new("round_trip_session"),
    );
    let static_methods = vec![
        synthetic_method(
            "round_trip_model",
            vec![("value", ty_class(models.clone(), vec![]), false)],
            ty_class(models.clone(), vec![]),
        ),
        synthetic_method(
            "round_trip_alias",
            vec![("value", ty_alias(thing_alias.clone()), false)],
            ty_alias(thing_alias.clone()),
        ),
        synthetic_method(
            "round_trip_enum",
            vec![("value", ty_alias(status_alias.clone()), true)],
            ty_alias(status_alias.clone()),
        ),
        synthetic_method(
            "round_trip_nested",
            vec![("value", ty_class(envelope.clone(), vec![]), false)],
            ty_class(envelope.clone(), vec![]),
        ),
        synthetic_method(
            "unsupported_media",
            vec![("value", Ty::Media(baml_base::MediaKind::Generic), false)],
            Ty::Media(baml_base::MediaKind::Generic),
        ),
    ];
    let pool = SymbolPool::from([
        synthetic_class(context.clone(), vec![("value", ty_string())]),
        synthetic_class(dashed.clone(), vec![("value", ty_int())]),
        synthetic_class(snake.clone(), vec![("value", ty_bool())]),
        synthetic_class(models.clone(), vec![("value", ty_string())]),
        synthetic_enum(status.clone(), &["ready", "done"]),
        synthetic_type_alias(status_alias.clone(), ty_enum(status), false),
        synthetic_type_alias(thing_alias.clone(), ty_class(models.clone(), vec![]), false),
        synthetic_class(
            holder.clone(),
            vec![
                ("context_thing", ty_class(context.clone(), vec![])),
                ("dashed_thing", ty_class(dashed, vec![])),
                ("snake_thing", ty_class(snake, vec![])),
            ],
        ),
        synthetic_class(envelope.clone(), vec![("holder", ty_class(holder, vec![]))]),
        synthetic_class(
            enum_holder.clone(),
            vec![("status", ty_alias(status_alias.clone()))],
        ),
        (
            round_trip,
            Symbol::Function(Function {
                name: BaseName::new("round_trip_context_thing"),
                generic_params: vec![],
                docstring: None,
                arguments: vec![FunctionArgument {
                    injected: false,
                    name: BaseName::new("value"),
                    docstring: None,
                    ty: ty_class(context.clone(), vec![]),
                    default: None,
                }],
                return_type: ty_class(context, vec![]),
                throws: None,
                watchers: vec![],
                origin: Origin {
                    source_file_path: "synthetic.baml".to_string(),
                    span_start: 0,
                },
            }),
        ),
        (
            shadowed_package,
            Symbol::Function(Function {
                name: BaseName::new("round_trip_models_thing"),
                generic_params: vec![],
                docstring: None,
                arguments: vec![
                    FunctionArgument {
                        injected: false,
                        name: BaseName::new("models"),
                        docstring: None,
                        ty: ty_string(),
                        default: None,
                    },
                    FunctionArgument {
                        injected: false,
                        name: BaseName::new("value"),
                        docstring: None,
                        ty: ty_class(models.clone(), vec![]),
                        default: None,
                    },
                ],
                return_type: ty_class(models.clone(), vec![]),
                throws: None,
                watchers: vec![],
                origin: Origin {
                    source_file_path: "synthetic.baml".to_string(),
                    span_start: 0,
                },
            }),
        ),
        (
            nested_packages,
            Symbol::Function(Function {
                name: BaseName::new("round_trip_envelope"),
                generic_params: vec![],
                docstring: None,
                arguments: vec![FunctionArgument {
                    injected: false,
                    name: BaseName::new("value"),
                    docstring: None,
                    ty: ty_class(envelope.clone(), vec![]),
                    default: None,
                }],
                return_type: ty_class(envelope, vec![]),
                throws: None,
                watchers: vec![],
                origin: Origin {
                    source_file_path: "synthetic.baml".to_string(),
                    span_start: 0,
                },
            }),
        ),
        (
            enum_round_trip,
            Symbol::Function(Function {
                name: BaseName::new("round_trip_enum_holder"),
                generic_params: vec![],
                docstring: None,
                arguments: vec![FunctionArgument {
                    injected: false,
                    name: BaseName::new("value"),
                    docstring: None,
                    ty: ty_class(enum_holder.clone(), vec![]),
                    default: None,
                }],
                return_type: ty_class(enum_holder, vec![]),
                throws: None,
                watchers: vec![],
                origin: Origin {
                    source_file_path: "synthetic.baml".to_string(),
                    span_start: 0,
                },
            }),
        ),
        round_trip_function(status_alias_round_trip, ty_alias(status_alias)),
        round_trip_function(thing_alias_round_trip, ty_alias(thing_alias)),
        (
            union_callback,
            Symbol::Function(Function {
                name: BaseName::new("call_cross_package_union_callback"),
                generic_params: vec![],
                docstring: None,
                arguments: vec![
                    FunctionArgument {
                        injected: false,
                        name: BaseName::new("callback"),
                        docstring: None,
                        ty: ty_callable(
                            vec![ty_union(vec![
                                ty_string(),
                                ty_class(models.clone(), vec![]),
                            ])],
                            ty_union(vec![ty_string(), ty_class(models.clone(), vec![])]),
                        ),
                        default: None,
                    },
                    FunctionArgument {
                        injected: false,
                        name: BaseName::new("value"),
                        docstring: None,
                        ty: ty_union(vec![ty_string(), ty_class(models.clone(), vec![])]),
                        default: None,
                    },
                ],
                return_type: ty_union(vec![ty_string(), ty_class(models, vec![])]),
                throws: None,
                watchers: vec![],
                origin: Origin {
                    source_file_path: "synthetic.baml".to_string(),
                    span_start: 0,
                },
            }),
        ),
        synthetic_defaulted_extract(defaulted_extract, "defaulted_extract", ty_string(), false),
        synthetic_defaulted_extract(
            defaulted_extract_spec,
            "defaulted_extract@spec",
            ty_class(
                Name::new(BaseName::new("ai"), vec![], BaseName::new("FunctionSpec")),
                vec![ty_string()],
            ),
            false,
        ),
        synthetic_defaulted_extract(
            defaulted_extract_stream,
            "defaulted_extract@stream",
            ty_class(
                Name::new(
                    BaseName::new("ai"),
                    vec![BaseName::new("stream")],
                    BaseName::new("Stream"),
                ),
                vec![ty_string()],
            ),
            true,
        ),
        synthetic_class_with_methods(static_factory, vec![], static_methods),
        // A real pool declares the capability classes the companions return;
        // the generator decides how they cross from the declaration.
        synthetic_capability_class(
            Name::new(BaseName::new("ai"), vec![], BaseName::new("FunctionSpec")),
            baml_sdkgen_types::ClassCrossing::FunctionSpec,
        ),
        // An opaque class crosses as the engine's reference: a function over
        // one is generated over the class's reference wrapper.
        (session.clone(), {
            let (_, symbol) = synthetic_class_with_methods(session.clone(), vec![], vec![]);
            let Symbol::Class(mut class) = symbol else {
                unreachable!("synthetic_class_with_methods builds a class")
            };
            class.crossing = baml_sdkgen_types::ClassCrossing::Opaque;
            Symbol::Class(class)
        }),
        (
            round_trip_session.clone(),
            Symbol::Function(Function {
                name: BaseName::new("round_trip_session"),
                generic_params: vec![],
                docstring: None,
                arguments: vec![FunctionArgument {
                    injected: false,
                    name: BaseName::new("sessions"),
                    docstring: None,
                    ty: Ty::List(Box::new(ty_class(session.clone(), vec![]))),
                    default: None,
                }],
                return_type: ty_union(vec![ty_class(session, vec![]), Ty::Null]),
                throws: None,
                watchers: vec![],
                origin: Origin {
                    source_file_path: "synthetic.baml".to_string(),
                    span_start: 0,
                },
            }),
        ),
        synthetic_capability_class(
            Name::new(
                BaseName::new("ai"),
                vec![BaseName::new("stream")],
                BaseName::new("Stream"),
            ),
            baml_sdkgen_types::ClassCrossing::Stream,
        ),
    ]);
    let output = sdkgen_go::to_source_code_with_bytecode(
        &pool,
        &[],
        NamingConvention::Language,
        "baml.local/sdk/baml_sdk",
    );
    stage_output(crate_dir, "package_edges", output);
}

fn synthetic_defaulted_extract(
    name: Name,
    function_name: &str,
    return_type: Ty,
    include_on_event: bool,
) -> (Name, Symbol) {
    let mut arguments = vec![
        FunctionArgument {
            injected: false,
            name: BaseName::new("text"),
            docstring: None,
            ty: ty_string(),
            default: None,
        },
        FunctionArgument {
            injected: false,
            name: BaseName::new("tone"),
            docstring: None,
            ty: ty_string(),
            default: Some(FunctionArgumentDefault::Literal(DefaultLiteral::Scalar(
                Literal::String("neutral".to_string()),
            ))),
        },
    ];
    if include_on_event {
        arguments.push(FunctionArgument {
            injected: true,
            name: BaseName::new("on_event"),
            docstring: None,
            ty: ty_union(vec![ty_callable(vec![ty_string()], Ty::Null), Ty::Null]),
            default: Some(FunctionArgumentDefault::Null),
        });
    }
    let function = Function {
        name: BaseName::new(function_name),
        generic_params: vec![],
        docstring: None,
        arguments,
        return_type,
        throws: None,
        watchers: vec![],
        origin: Origin {
            source_file_path: "synthetic.baml".to_string(),
            span_start: 0,
        },
    };
    (name, Symbol::Function(function))
}

fn synthetic_class(name: Name, properties: Vec<(&str, Ty)>) -> (Name, Symbol) {
    synthetic_class_with_methods(name, properties, vec![])
}

fn synthetic_class_with_methods(
    name: Name,
    properties: Vec<(&str, Ty)>,
    static_methods: Vec<Function>,
) -> (Name, Symbol) {
    let class = Class {
        crossing: baml_sdkgen_types::ClassCrossing::Fields,
        name: name.clone(),
        generic_params: vec![],
        docstring: None,
        properties: properties
            .into_iter()
            .map(|(name, ty)| ClassProperty {
                name: BaseName::new(name),
                docstring: None,
                ty,
                json_fallback: false,
                json_flatten: false,
                json_rename: None,
            })
            .collect(),
        static_methods,
        instance_methods: vec![],
        origin: Origin {
            source_file_path: "synthetic.baml".to_string(),
            span_start: 0,
        },
        json_omit_nulls: false,
    };
    (name, Symbol::Class(class))
}

/// A generic standard-library class whose crossing is its own: it has no
/// fields a host reads.
fn synthetic_capability_class(
    name: Name,
    crossing: baml_sdkgen_types::ClassCrossing,
) -> (Name, Symbol) {
    let (name, symbol) = synthetic_class_with_methods(name, vec![], vec![]);
    let Symbol::Class(mut class) = symbol else {
        unreachable!("synthetic_class_with_methods builds a class")
    };
    class.crossing = crossing;
    class.generic_params = vec![BaseName::new("T")];
    (name, Symbol::Class(class))
}

/// A Go-only fixture of shapes that broke the native back end and that no
/// shared fixture happened to contain (review of #5857): a union holding an
/// optional union, also through an alias and as a class field; a doc
/// comment that mentions `big.` above a function that does not spell
/// `big.Int`; a function with two defaulted parameters; a parameter named
/// `new`; and a union with two list members (generated when returned,
/// skipped when taken). Its
/// `native_vet` test type-checks the native package.
fn stage_native_edges(crate_dir: &Path) {
    let user = |name: &str| Name::new(BaseName::new("user"), vec![], BaseName::new(name));
    let ab = user("AB");
    let holder = user("Holder");
    let nested = || {
        ty_union(vec![
            ty_union(vec![ty_int(), ty_string(), Ty::Null]),
            ty_bool(),
        ])
    };
    let through_alias = || {
        ty_union(vec![
            ty_union(vec![ty_alias(ab.clone()), Ty::Null]),
            ty_bool(),
        ])
    };
    let mut documented = round_trip_function(user("ib"), ty_union(vec![ty_int(), Ty::Bigint]));
    if let Symbol::Function(function) = &mut documented.1 {
        function.docstring = Some("Returns a big.Int or an int. See big.NewInt.".to_string());
    }
    let mut def_two = round_trip_function(user("def_two"), ty_int());
    if let Symbol::Function(function) = &mut def_two.1 {
        function.arguments = synthetic_method(
            "def_two",
            vec![("a", ty_int(), true), ("b", ty_int(), true)],
            ty_int(),
        )
        .arguments;
    }
    // A parameter named `new`: the body must not call Go's `new`.
    let mut with_new = round_trip_function(user("with_new"), Ty::List(Box::new(ty_int())));
    if let Symbol::Function(function) = &mut with_new.1 {
        function.arguments =
            synthetic_method("with_new", vec![("new", ty_int(), false)], ty_int()).arguments;
    }
    // A union with two list members: returned, it is generated; taken, it
    // is skipped (the library cannot pick the member of a list).
    let ambiguous_lists = ty_union(vec![
        Ty::List(Box::new(ty_int())),
        Ty::List(Box::new(ty_string())),
    ]);
    let mut gives_lists = round_trip_function(user("gives_lists"), ambiguous_lists.clone());
    if let Symbol::Function(function) = &mut gives_lists.1 {
        function.arguments =
            synthetic_method("gives_lists", vec![("n", ty_int(), false)], ty_int()).arguments;
    }
    let mut takes_lists = round_trip_function(user("takes_lists"), ty_int());
    if let Symbol::Function(function) = &mut takes_lists.1 {
        function.arguments = synthetic_method(
            "takes_lists",
            vec![("x", ambiguous_lists.clone(), false)],
            ty_int(),
        )
        .arguments;
    }
    // The four flat-union cases of format 3: a member repeated inside an
    // optional union, an alias repeating a member, null nested two unions
    // deep, and null added to an alias that is already nullable.
    let a1 = user("A1");
    let na = user("NA");
    let repeated = ty_union(vec![
        ty_union(vec![ty_int(), ty_bool(), Ty::Null]),
        ty_bool(),
    ]);
    let alias_repeated = ty_union(vec![ty_alias(a1.clone()), ty_bool()]);
    let deep_null = ty_union(vec![
        ty_union(vec![ty_union(vec![ty_bool(), Ty::Null]), ty_int()]),
        ty_bool(),
    ]);
    let nullable_alias = ty_union(vec![ty_alias(na.clone()), Ty::Null]);
    // Unions the library writes as one type, with no member index: an enum
    // next to its own variant (also nullable, and in a class field), two
    // variants of one enum, and lists of an enum and of its variant.
    let e0 = user("E0");
    let variant = |name: &str| Ty::EnumVariant(e0.clone(), BaseName::new(name));
    let enum_and_variant = || ty_union(vec![ty_enum(e0.clone()), variant("A")]);
    let collapsed_holder = user("CollapsedHolder");
    let pool = SymbolPool::from([
        synthetic_enum(e0.clone(), &["A", "B"]),
        round_trip_function(user("enum_and_variant"), enum_and_variant()),
        round_trip_function(
            user("nullable_variant_and_enum"),
            ty_union(vec![
                ty_union(vec![variant("A"), Ty::Null]),
                ty_enum(e0.clone()),
            ]),
        ),
        round_trip_function(
            user("two_variants"),
            ty_union(vec![variant("A"), variant("B")]),
        ),
        round_trip_function(
            user("enum_lists"),
            ty_union(vec![
                Ty::List(Box::new(ty_enum(e0.clone()))),
                Ty::List(Box::new(variant("A"))),
            ]),
        ),
        synthetic_class(collapsed_holder.clone(), vec![("v", enum_and_variant())]),
        round_trip_function(
            user("round_trip_collapsed_holder"),
            ty_class(collapsed_holder, vec![]),
        ),
        synthetic_type_alias(a1, ty_union(vec![ty_int(), ty_bool()]), false),
        synthetic_type_alias(na, ty_union(vec![ty_int(), Ty::Null]), false),
        round_trip_function(user("flat_repeated"), repeated),
        round_trip_function(user("flat_alias_repeated"), alias_repeated),
        round_trip_function(user("flat_deep_null"), deep_null),
        round_trip_function(user("flat_nullable_alias"), nullable_alias),
        synthetic_type_alias(ab.clone(), ty_union(vec![ty_int(), ty_string()]), false),
        synthetic_class(holder.clone(), vec![("v", nested())]),
        round_trip_function(user("direct"), nested()),
        round_trip_function(user("through_alias"), through_alias()),
        round_trip_function(user("round_trip_holder"), ty_class(holder, vec![])),
        round_trip_function(user("nested_list"), Ty::List(Box::new(nested()))),
        documented,
        def_two,
        with_new,
        gives_lists,
        takes_lists,
    ]);
    let output = sdkgen_go::to_source_code_with_bytecode(
        &pool,
        &[],
        NamingConvention::Language,
        "baml.local/sdk/baml_sdk",
    );
    stage_output(crate_dir, NATIVE_EDGES, output);
    stage_native_sdk(crate_dir, NATIVE_EDGES, &pool, &[]);
}

const NATIVE_EDGES: &str = "native_edges";

fn synthetic_method(name: &str, arguments: Vec<(&str, Ty, bool)>, return_type: Ty) -> Function {
    Function {
        name: BaseName::new(name),
        generic_params: vec![],
        docstring: None,
        arguments: arguments
            .into_iter()
            .map(|(name, ty, defaulted)| FunctionArgument {
                injected: false,
                name: BaseName::new(name),
                docstring: None,
                ty,
                default: defaulted.then_some(
                    baml_sdkgen_types::FunctionArgumentDefault::Expression { source: None },
                ),
            })
            .collect(),
        return_type,
        throws: None,
        watchers: vec![],
        origin: Origin {
            source_file_path: "synthetic.baml".to_string(),
            span_start: 0,
        },
    }
}

fn synthetic_enum(name: Name, variants: &[&str]) -> (Name, Symbol) {
    let enum_ = Enum {
        name: name.clone(),
        docstring: None,
        variants: variants
            .iter()
            .map(|variant| EnumVariant {
                name: BaseName::new(*variant),
                docstring: None,
                value: (*variant).to_string(),
                json_rename: None,
            })
            .collect(),
        origin: Origin {
            source_file_path: "synthetic.baml".to_string(),
            span_start: 0,
        },
    };
    (name, Symbol::Enum(enum_))
}

fn synthetic_type_alias(name: Name, resolves_to: Ty, recursive: bool) -> (Name, Symbol) {
    let alias = TypeAlias {
        name: name.clone(),
        resolves_to,
        recursive,
        origin: Origin {
            source_file_path: "synthetic.baml".to_string(),
            span_start: 0,
        },
    };
    (name, Symbol::TypeAlias(alias))
}

fn round_trip_function(name: Name, ty: Ty) -> (Name, Symbol) {
    let function = Function {
        name: name.name().clone(),
        generic_params: vec![],
        docstring: None,
        arguments: vec![FunctionArgument {
            injected: false,
            name: BaseName::new("value"),
            docstring: None,
            ty: ty.clone(),
            default: None,
        }],
        return_type: ty,
        throws: None,
        watchers: vec![],
        origin: Origin {
            source_file_path: "synthetic.baml".to_string(),
            span_start: 0,
        },
    };
    (name, Symbol::Function(function))
}
