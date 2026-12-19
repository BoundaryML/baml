mod naming;

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    fmt::Write as _,
    path::PathBuf,
};

use baml_sdkgen_types::{
    CallableParam, Class, ClassCrossing, ClassProperty, CodegenFunctionParamMode, Enum, Function,
    Name, Symbol, SymbolPool, Ty, is_synthetic_effect_param,
};

use crate::naming::{BamlFqn, CppName, CppNameKind, CppNames, GeneratorIdent, NameRequest};

pub type UserBamlFile = PathBuf;

pub fn to_source_code_with_bytecode(
    pool: &SymbolPool,
    user_baml_files: &[UserBamlFile],
    baml_bytecode: &[u8],
) -> HashMap<PathBuf, String> {
    to_source_code_with_optional_metadata(pool, user_baml_files, baml_bytecode, None)
}

pub fn to_source_code_with_bytecode_and_metadata(
    pool: &SymbolPool,
    user_baml_files: &[UserBamlFile],
    baml_bytecode: &[u8],
    embedded_baml_toml: &str,
) -> HashMap<PathBuf, String> {
    to_source_code_with_optional_metadata(
        pool,
        user_baml_files,
        baml_bytecode,
        Some(embedded_baml_toml),
    )
}

fn to_source_code_with_optional_metadata(
    pool: &SymbolPool,
    user_baml_files: &[UserBamlFile],
    baml_bytecode: &[u8],
    embedded_baml_toml: Option<&str>,
) -> HashMap<PathBuf, String> {
    let mut skipped: Vec<String> = Vec::new();

    let names = CppNames::allocate(&collect_requests(pool));

    let mut pool_names: Vec<_> = pool.keys().collect();
    pool_names.sort();

    let mut enums: Vec<EmittedEnum> = Vec::new();
    let mut emitted_types: BTreeSet<Name> = BTreeSet::new();
    for name in &pool_names {
        if skip_symbol(name) {
            continue;
        }
        if let Symbol::Enum(enum_def) = &pool[*name] {
            enums.push(emit_enum(&names, name, enum_def));
            emitted_types.insert((*name).clone());
        }
    }

    let emit_type = |name: &Name,
                     emitted_types: &BTreeSet<Name>,
                     boxed: &BTreeSet<Name>|
     -> Result<Option<EmittedType>, String> {
        match &pool[name] {
            Symbol::Class(class_def) => {
                Ok(
                    emit_class(pool, &names, name, class_def, emitted_types, boxed)?
                        .map(EmittedType::Class),
                )
            }
            Symbol::TypeAlias(alias) if alias.recursive => {
                Ok(
                    emit_alias_wrapper(pool, &names, name, alias, emitted_types, boxed)?
                        .map(EmittedType::Class),
                )
            }
            Symbol::TypeAlias(alias) => {
                Ok(
                    emit_alias_using(pool, &names, name, alias, emitted_types, boxed)?
                        .map(EmittedType::Using),
                )
            }
            Symbol::Enum(_) | Symbol::Function(_) => unreachable!(),
        }
    };
    let mut classes: Vec<EmittedType> = Vec::new();
    let mut pending: Vec<&Name> = pool_names
        .iter()
        .copied()
        .filter(|name| {
            if skip_symbol(name) {
                return false;
            }
            match &pool[*name] {
                Symbol::Class(class_def) => class_def.generic_params.is_empty(),
                Symbol::TypeAlias(_) => true,
                Symbol::Enum(_) | Symbol::Function(_) => false,
            }
        })
        .collect();
    loop {
        let mut progressed = false;
        let mut still_pending = Vec::new();
        for name in pending {
            match emit_type(name, &emitted_types, &BTreeSet::new()) {
                Ok(Some(emitted)) => {
                    classes.push(emitted);
                    emitted_types.insert(name.clone());
                    progressed = true;
                }
                Ok(None) => still_pending.push(name),
                Err(reason) => {
                    skipped.push(format!("{name}: {reason}"));
                    progressed = true;
                }
            }
        }
        pending = still_pending;
        if pending.is_empty() || !progressed {
            break;
        }
    }
    if !pending.is_empty() {
        let mut cycle_set: BTreeSet<Name> = pending.iter().map(|n| (*n).clone()).collect();
        loop {
            for name in &cycle_set {
                if is_plain_alias(pool, name) {
                    emitted_types.remove(name);
                } else {
                    emitted_types.insert(name.clone());
                }
            }
            let mut round = Vec::new();
            let mut failed = Vec::new();
            let mut cycle_pending: Vec<&Name> = cycle_set.iter().collect();
            loop {
                let mut progressed = false;
                let mut still_pending = Vec::new();
                for name in cycle_pending {
                    match emit_type(name, &emitted_types, &cycle_set) {
                        Ok(Some(emitted)) => {
                            round.push(emitted);
                            emitted_types.insert(name.clone());
                            progressed = true;
                        }
                        Ok(None) => still_pending.push(name),
                        Err(_) => {
                            failed.push(name.clone());
                            progressed = true;
                        }
                    }
                }
                cycle_pending = still_pending;
                if cycle_pending.is_empty() || !progressed {
                    break;
                }
            }
            failed.extend(cycle_pending.into_iter().cloned());
            if failed.is_empty() {
                classes.extend(round);
                break;
            }
            for name in failed {
                emitted_types.remove(&name);
                cycle_set.remove(&name);
                skipped.push(format!("{name}: depends on a type this slice cannot emit"));
            }
            if cycle_set.is_empty() {
                break;
            }
        }
    }

    let mut complete_types = BTreeSet::new();
    for emitted in &mut classes {
        let EmittedType::Class(class) = emitted else {
            let EmittedType::Using(alias) = emitted else {
                unreachable!()
            };
            complete_types.insert(alias.pool_name.clone());
            continue;
        };
        if let EmittedShape::AliasWrapper(_) = class.shape {
            complete_types.insert(class.pool_name.clone());
            continue;
        }
        let Symbol::Class(class_def) = &pool[&class.pool_name] else {
            unreachable!()
        };
        for (methods, is_static) in [
            (&class_def.static_methods, true),
            (&class_def.instance_methods, false),
        ] {
            for method in methods {
                if !method.generic_params.is_empty() {
                    skipped.push(format!(
                        "{}.{}: generic method (post-step-8)",
                        class.pool_name, method.name
                    ));
                    continue;
                }
                if !is_static && matches!(class.shape, EmittedShape::Carried) {
                    skipped.push(format!(
                        "{}.{}: instance method of a class whose values are the runtime's \
                         own value type (no generated receiver)",
                        class.pool_name, method.name
                    ));
                    continue;
                }
                if let Some(reason) = in_class_declaration_issue(pool, method, &complete_types) {
                    skipped.push(format!("{}.{}: {reason}", class.pool_name, method.name));
                    continue;
                }
                let fqn = BamlFqn::member(&class.pool_name, method.name.as_str());
                match emit_callable(
                    pool,
                    &names,
                    &fqn,
                    CppNameKind::Method,
                    method,
                    &emitted_types,
                ) {
                    Ok(emitted_fn) => {
                        if is_static {
                            class.static_methods.push(emitted_fn);
                        } else {
                            class.instance_methods.push(emitted_fn);
                        }
                    }
                    Err(reason) => {
                        skipped.push(format!("{}.{}: {reason}", class.pool_name, method.name));
                    }
                }
            }
        }
        complete_types.insert(class.pool_name.clone());
    }

    let mut fns_by_namespace: BTreeMap<Vec<String>, Vec<EmittedFn>> = BTreeMap::new();
    for name in &pool_names {
        let Symbol::Function(function) = &pool[*name] else {
            continue;
        };
        if skip_symbol(name) {
            skipped.push(format!("{name}: companion functions (post-step-8)"));
            continue;
        }
        if !function.generic_params.is_empty() {
            skipped.push(format!("{name}: generic function (post-step-8)"));
            continue;
        }
        match emit_callable(
            pool,
            &names,
            &BamlFqn::symbol(name),
            CppNameKind::Function,
            function,
            &emitted_types,
        ) {
            Ok(emitted) => {
                let ns = allocated_namespace(&names, name);
                fns_by_namespace.entry(ns).or_default().push(emitted);
            }
            Err(reason) => skipped.push(format!("{name}: {reason}")),
        }
    }

    let mut out = HashMap::new();
    out.insert(
        PathBuf::from("include/baml_sdk.h"),
        render_header(&enums, &classes, &fns_by_namespace, &skipped),
    );
    out.insert(
        PathBuf::from("src/bindings.cc"),
        render_bindings(&classes, &fns_by_namespace),
    );
    out.insert(
        PathBuf::from("src/_inlinedbaml.cc"),
        render_inlinedbaml(user_baml_files, baml_bytecode, embedded_baml_toml),
    );
    out.insert(PathBuf::from("CMakeLists.txt"), CMAKE_LISTS.to_string());
    for (rel, content) in BRIDGE_HEADERS {
        out.insert(PathBuf::from(rel), (*content).to_string());
    }
    for (rel, gz) in PB_SOURCES {
        out.insert(PathBuf::from(rel), gunzip(rel, gz));
    }
    out
}

const CMAKE_LISTS: &str = "\
# Generated by sdkgen_cpp - do not edit.
# Usage: add_subdirectory(baml_sdk) then target_link_libraries(app baml::sdk).
cmake_minimum_required(VERSION 3.16)
project(baml_sdk LANGUAGES CXX)

# Pinned protobuf-lite runtime; must match the vendored pb sources under
# src/pb/. See cmake/fetch_protobuf.cmake for offline/dev overrides.
include(${CMAKE_CURRENT_SOURCE_DIR}/cmake/fetch_protobuf.cmake)

add_library(baml_sdk STATIC
  src/bindings.cc
  src/_inlinedbaml.cc
  src/pb/baml_handle.pb.cc
  src/pb/baml_inbound.pb.cc
  src/pb/baml_outbound.pb.cc
  src/pb/baml_type.pb.cc
)
add_library(baml::sdk ALIAS baml_sdk)

target_include_directories(baml_sdk PUBLIC ${CMAKE_CURRENT_SOURCE_DIR}/include)
target_compile_features(baml_sdk PUBLIC cxx_std_17)

# The bridge dlopens the shared BAML runtime at first use and waits on call
# envelopes; the only link-time dependencies are the pinned protobuf-lite
# runtime, the platform loader, and threads.
find_package(Threads REQUIRED)
target_link_libraries(baml_sdk
  PUBLIC protobuf::libprotobuf-lite Threads::Threads ${CMAKE_DL_LIBS})
";

const PB_SOURCES: &[(&str, &[u8])] = &[
    (
        "include/baml_bridge/cffi/v1/baml_handle.pb.h",
        include_bytes!(concat!(env!("OUT_DIR"), "/baml_handle.pb.h.gz")),
    ),
    (
        "include/baml_bridge/cffi/v1/baml_inbound.pb.h",
        include_bytes!(concat!(env!("OUT_DIR"), "/baml_inbound.pb.h.gz")),
    ),
    (
        "include/baml_bridge/cffi/v1/baml_outbound.pb.h",
        include_bytes!(concat!(env!("OUT_DIR"), "/baml_outbound.pb.h.gz")),
    ),
    (
        "include/baml_bridge/cffi/v1/baml_type.pb.h",
        include_bytes!(concat!(env!("OUT_DIR"), "/baml_type.pb.h.gz")),
    ),
    (
        "src/pb/baml_handle.pb.cc",
        include_bytes!(concat!(env!("OUT_DIR"), "/baml_handle.pb.cc.gz")),
    ),
    (
        "src/pb/baml_inbound.pb.cc",
        include_bytes!(concat!(env!("OUT_DIR"), "/baml_inbound.pb.cc.gz")),
    ),
    (
        "src/pb/baml_outbound.pb.cc",
        include_bytes!(concat!(env!("OUT_DIR"), "/baml_outbound.pb.cc.gz")),
    ),
    (
        "src/pb/baml_type.pb.cc",
        include_bytes!(concat!(env!("OUT_DIR"), "/baml_type.pb.cc.gz")),
    ),
];

fn gunzip(name: &str, gz: &[u8]) -> String {
    use std::io::Read as _;
    let mut out = String::new();
    flate2::read::GzDecoder::new(gz)
        .read_to_string(&mut out)
        .unwrap_or_else(|e| panic!("embedded {name} failed to decompress: {e}"));
    out
}

const BRIDGE_HEADERS: &[(&str, &str)] = &[
    (
        "cmake/fetch_protobuf.cmake",
        include_str!("../../bridge_cpp/cmake/fetch_protobuf.cmake"),
    ),
    (
        "include/baml_cffi.h",
        include_str!("../../../../crates/bridge_cffi/include/baml_cffi.h"),
    ),
    (
        "include/baml/arg.h",
        include_str!("../../bridge_cpp/include/baml/arg.h"),
    ),
    (
        "include/baml/baml.h",
        include_str!("../../bridge_cpp/include/baml/baml.h"),
    ),
    (
        "include/baml/bigint.h",
        include_str!("../../bridge_cpp/include/baml/bigint.h"),
    ),
    (
        "include/baml/box.h",
        include_str!("../../bridge_cpp/include/baml/box.h"),
    ),
    (
        "include/baml/buffer.h",
        include_str!("../../bridge_cpp/include/baml/buffer.h"),
    ),
    (
        "include/baml/codec.h",
        include_str!("../../bridge_cpp/include/baml/codec.h"),
    ),
    (
        "include/baml/errors.h",
        include_str!("../../bridge_cpp/include/baml/errors.h"),
    ),
    (
        "include/baml/invocation.h",
        include_str!("../../bridge_cpp/include/baml/invocation.h"),
    ),
    (
        "include/baml/future.h",
        include_str!("../../bridge_cpp/include/baml/future.h"),
    ),
    (
        "include/baml/lit.h",
        include_str!("../../bridge_cpp/include/baml/lit.h"),
    ),
    (
        "include/baml/media.h",
        include_str!("../../bridge_cpp/include/baml/media.h"),
    ),
    (
        "include/baml/runtime.h",
        include_str!("../../bridge_cpp/include/baml/runtime.h"),
    ),
    (
        "include/baml/spec.h",
        include_str!("../../bridge_cpp/include/baml/spec.h"),
    ),
    (
        "include/baml/version.h",
        include_str!("../../bridge_cpp/include/baml/version.h"),
    ),
    (
        "include/baml/variant.h",
        include_str!("../../bridge_cpp/include/baml/variant.h"),
    ),
    (
        "include/baml/detail/call.h",
        include_str!("../../bridge_cpp/include/baml/detail/call.h"),
    ),
    (
        "include/baml/detail/host_value.h",
        include_str!("../../bridge_cpp/include/baml/detail/host_value.h"),
    ),
    (
        "include/baml/detail/loader.h",
        include_str!("../../bridge_cpp/include/baml/detail/loader.h"),
    ),
    (
        "include/baml/detail/proto.h",
        include_str!("../../bridge_cpp/include/baml/detail/proto.h"),
    ),
    (
        "include/baml/detail/registry.h",
        include_str!("../../bridge_cpp/include/baml/detail/registry.h"),
    ),
];

const OPTS_MEMBER: &str = "opts";

const ASYNC_MEMBER: &str = "async";

fn collect_requests(pool: &SymbolPool) -> BTreeSet<NameRequest> {
    let mut requests = BTreeSet::new();
    for (name, symbol) in pool {
        if skip_symbol(name) {
            continue;
        }
        match symbol {
            Symbol::Enum(enum_def) => {
                request_namespace_segments(&mut requests, name);
                requests.insert(NameRequest::new(BamlFqn::symbol(name), CppNameKind::Enum));
                for variant in &enum_def.variants {
                    requests.insert(NameRequest::new(
                        BamlFqn::member(name, variant.name.as_str()),
                        CppNameKind::EnumVariant,
                    ));
                }
            }
            Symbol::Class(class_def) => {
                if !class_def.generic_params.is_empty() {
                    continue;
                }
                request_namespace_segments(&mut requests, name);
                requests.insert(NameRequest::new(BamlFqn::symbol(name), CppNameKind::Class));
                match class_form(class_def) {
                    ClassForm::Fields(properties) => {
                        for prop in properties {
                            requests.insert(NameRequest::new(
                                BamlFqn::member(name, prop.name.as_str()),
                                CppNameKind::Field,
                            ));
                        }
                    }
                    ClassForm::Opaque
                    | ClassForm::Carried
                    | ClassForm::Proxied
                    | ClassForm::Handle => {}
                }
                for method in class_def
                    .static_methods
                    .iter()
                    .chain(&class_def.instance_methods)
                {
                    if !method.generic_params.is_empty() {
                        continue;
                    }
                    let method_fqn = BamlFqn::member(name, method.name.as_str());
                    requests.insert(NameRequest::new(method_fqn.clone(), CppNameKind::Method));
                    requests.insert(async_request(&method_fqn, method));
                    request_callable_members(&mut requests, &method_fqn, method);
                }
            }
            Symbol::Function(function) => {
                if !function.generic_params.is_empty() {
                    continue;
                }
                request_namespace_segments(&mut requests, name);
                let fqn = BamlFqn::symbol(name);
                requests.insert(function_request(name));
                requests.insert(async_request(&fqn, function));
                request_callable_members(&mut requests, &fqn, function);
            }
            Symbol::TypeAlias(alias) => {
                request_namespace_segments(&mut requests, name);
                if alias.recursive {
                    requests.insert(NameRequest::new(BamlFqn::symbol(name), CppNameKind::Class));
                    requests.insert(alias_value_field_request(name));
                } else {
                    requests.insert(NameRequest::new(
                        BamlFqn::symbol(name),
                        CppNameKind::TypeAlias,
                    ));
                }
            }
        }
    }
    requests
}

fn request_namespace_segments(requests: &mut BTreeSet<NameRequest>, name: &Name) {
    let segments = naming::source_ns(name);
    for depth in 0..segments.len() {
        let segment = Name::new(
            baml_base::Name::from("user"),
            segments[..depth]
                .iter()
                .map(|seg| baml_base::Name::from(&**seg))
                .collect(),
            baml_base::Name::from(&*segments[depth]),
        );
        requests.insert(NameRequest::new(
            BamlFqn::symbol(&segment),
            CppNameKind::Namespace,
        ));
    }
}

fn request_callable_members(
    requests: &mut BTreeSet<NameRequest>,
    fqn: &BamlFqn,
    function: &Function,
) {
    for arg in function.arguments.iter().filter(|arg| !arg.injected) {
        requests.insert(NameRequest::new(
            fqn.child(arg.name.as_str()),
            CppNameKind::Parameter,
        ));
    }
    if function
        .arguments
        .iter()
        .any(|arg| !arg.injected && arg.default.is_some())
    {
        requests.insert(opts_request(fqn, function));
        for arg in function
            .arguments
            .iter()
            .filter(|arg| !arg.injected && arg.default.is_some())
        {
            requests.insert(setter_request(fqn, arg.name.as_str()));
        }
    }
}

#[cfg(test)]
mod injected_argument_tests {
    use baml_base::Name as BaseName;
    use baml_sdkgen_types::{FunctionArgument, FunctionArgumentDefault, Origin};

    use super::*;

    #[test]
    fn bigint_literal_return_type_does_not_hide_callable() {
        let name = Name::new(BaseName::new("user"), vec![], BaseName::new("exact"));
        let function = Function {
            name: BaseName::new("exact"),
            generic_params: vec![],
            docstring: None,
            arguments: vec![],
            return_type: Ty::Literal(
                baml_base::Literal::Bigint(42.into()),
                baml_sdkgen_types::Freshness::Regular,
            ),
            throws: None,
            watchers: vec![],
            origin: Origin {
                source_file_path: "bigint.baml".to_string(),
                span_start: 0,
            },
        };
        let files = to_source_code_with_bytecode(
            &SymbolPool::from([(name, Symbol::Function(function))]),
            &[],
            &[],
        );
        let header = &files[&PathBuf::from("include/baml_sdk.h")];
        let bindings = &files[&PathBuf::from("src/bindings.cc")];
        assert!(header.contains("::baml::bigint exact("), "{header}");
        assert!(bindings.contains("\"user.exact\""), "{bindings}");
    }

    #[test]
    fn unit_return_is_a_void_function() {
        let unit = Ty::Null;
        let name = Name::new(BaseName::new("user"), vec![], BaseName::new("settle"));
        let function = Function {
            name: BaseName::new("settle"),
            generic_params: vec![],
            docstring: None,
            arguments: vec![],
            return_type: unit,
            throws: None,
            watchers: vec![],
            origin: Origin {
                source_file_path: "unit.baml".to_string(),
                span_start: 0,
            },
        };
        let files = to_source_code_with_bytecode(
            &SymbolPool::from([(name, Symbol::Function(function))]),
            &[],
            &[],
        );
        let header = &files[&PathBuf::from("include/baml_sdk.h")];
        assert!(header.contains("void settle("), "{header}");
        assert!(!header.contains("std::monostate settle("), "{header}");
    }

    #[test]
    fn injected_callback_does_not_hide_callable() {
        let name = Name::new(
            BaseName::new("user"),
            vec![BaseName::new("review")],
            BaseName::new("extract"),
        );
        let callback = Ty::Function {
            params: Box::new([CallableParam {
                name: None,
                ty: Ty::String,
                mode: CodegenFunctionParamMode::Required,
            }]),
            ret: Box::new(Ty::Null),
            throws: Box::new(Ty::Never),
        };
        let function = Function {
            name: BaseName::new("extract"),
            generic_params: vec![],
            docstring: None,
            arguments: vec![
                FunctionArgument {
                    name: BaseName::new("input"),
                    docstring: None,
                    ty: Ty::String,
                    default: None,
                    injected: false,
                },
                FunctionArgument {
                    name: BaseName::new("on_event"),
                    docstring: None,
                    ty: Ty::Union(Box::new([callback, Ty::Null])),
                    default: Some(FunctionArgumentDefault::Null),
                    injected: true,
                },
            ],
            return_type: Ty::String,
            throws: None,
            watchers: vec![],
            origin: Origin {
                source_file_path: "review.baml".to_string(),
                span_start: 0,
            },
        };
        let files = to_source_code_with_bytecode(
            &SymbolPool::from([(name, Symbol::Function(function))]),
            &[],
            &[],
        );
        let header = &files[&PathBuf::from("include/baml_sdk.h")];
        let bindings = &files[&PathBuf::from("src/bindings.cc")];

        assert!(
            header.contains(
                "extract(const std::string& input, const ::baml_sdk::baml_options& baml = {})"
            ),
            "{header}"
        );
        assert!(!header.contains("on_event"), "{header}");
        assert!(bindings.contains("\"user.review.extract\""), "{bindings}");
    }
}

fn is_host_value(pool: &SymbolPool, name: &Name) -> bool {
    match pool.get(name) {
        Some(Symbol::Class(class_def)) => match class_def.crossing {
            ClassCrossing::HostValue => true,
            ClassCrossing::Fields
            | ClassCrossing::Opaque
            | ClassCrossing::Stream
            | ClassCrossing::FunctionSpec
            | ClassCrossing::Media(_)
            | ClassCrossing::Prompt => false,
        },
        Some(Symbol::Enum(_) | Symbol::TypeAlias(_) | Symbol::Function(_)) | None => false,
    }
}

fn skip_symbol(name: &Name) -> bool {
    name.name().as_str().contains('$')
}

fn is_plain_alias(pool: &SymbolPool, name: &Name) -> bool {
    matches!(pool.get(name), Some(Symbol::TypeAlias(alias)) if !alias.recursive)
}

fn function_request(name: &Name) -> NameRequest {
    NameRequest::new(BamlFqn::symbol(name), CppNameKind::Function)
}

fn alias_value_field_request(alias: &Name) -> NameRequest {
    NameRequest::synthesized(BamlFqn::member(alias, "value"), CppNameKind::Field, "value")
}

fn opts_request(callable: &BamlFqn, function: &Function) -> NameRequest {
    NameRequest::synthesized(
        callable.child(OPTS_MEMBER),
        CppNameKind::OptsStruct,
        &format!("{}_opts", function.name.as_str()),
    )
}

fn async_request(callable: &BamlFqn, function: &Function) -> NameRequest {
    NameRequest::synthesized(
        callable.child(ASYNC_MEMBER),
        CppNameKind::Function,
        &format!("{}_async", function.name.as_str()),
    )
}

fn setter_request(callable: &BamlFqn, param: &str) -> NameRequest {
    NameRequest::synthesized(
        callable.child(OPTS_MEMBER).child(param),
        CppNameKind::Setter,
        &format!("set_{param}"),
    )
}

fn allocated_namespace(names: &CppNames, name: &Name) -> Vec<String> {
    let source: Vec<Box<str>> = naming::source_ns(name);
    names
        .ns_path(&source)
        .iter()
        .map(std::string::ToString::to_string)
        .collect()
}

fn compose_doc(
    summary: Option<&String>,
    section: &str,
    members: &[(String, Option<String>)],
) -> Option<String> {
    let mut doc = summary.cloned().unwrap_or_default();
    if members.iter().any(|(_, d)| d.is_some()) {
        if !doc.is_empty() {
            doc.push_str("\n\n");
        }
        doc.push_str(section);
        for (name, member_doc) in members {
            match member_doc {
                Some(text) => {
                    let text = text.replace('\n', " ");
                    let _ = write!(doc, "\n    {name}: {text}");
                }
                None => {
                    let _ = write!(doc, "\n    {name}");
                }
            }
        }
    }
    if doc.is_empty() { None } else { Some(doc) }
}

struct EmittedEnum {
    ns: Vec<String>,
    name: CppName,
    doc: Option<String>,
    variants: Vec<(CppName, String)>,
}

fn emit_enum(names: &CppNames, name: &Name, enum_def: &Enum) -> EmittedEnum {
    EmittedEnum {
        ns: allocated_namespace(names, name),
        name: names
            .get(&NameRequest::new(BamlFqn::symbol(name), CppNameKind::Enum))
            .clone(),
        doc: compose_doc(
            enum_def.docstring.as_ref(),
            "Members:",
            &enum_def
                .variants
                .iter()
                .map(|v| (v.name.to_string(), v.docstring.clone()))
                .collect::<Vec<_>>(),
        ),
        variants: enum_def
            .variants
            .iter()
            .map(|v| {
                (
                    names
                        .get(&NameRequest::new(
                            BamlFqn::member(name, v.name.as_str()),
                            CppNameKind::EnumVariant,
                        ))
                        .clone(),
                    v.value.clone(),
                )
            })
            .collect(),
    }
}

enum ClassForm<'a> {
    Fields(&'a [ClassProperty]),
    Opaque,
    Carried,
    Proxied,
    Handle,
}

fn class_form(class_def: &Class) -> ClassForm<'_> {
    match class_def.crossing {
        ClassCrossing::Fields => ClassForm::Fields(&class_def.properties),
        ClassCrossing::Opaque => ClassForm::Opaque,
        ClassCrossing::Media(_) | ClassCrossing::Prompt => ClassForm::Carried,
        ClassCrossing::Stream | ClassCrossing::FunctionSpec => ClassForm::Proxied,
        ClassCrossing::HostValue => ClassForm::Handle,
    }
}

struct EmittedField {
    name: CppName,
    ty: String,
}

enum EmittedShape {
    Fields(Vec<EmittedField>),
    AliasWrapper(EmittedField),
    Opaque,
    Carried,
}

struct EmittedClass {
    pool_name: Name,
    ns: Vec<String>,
    name: CppName,
    doc: Option<String>,
    shape: EmittedShape,
    static_methods: Vec<EmittedFn>,
    instance_methods: Vec<EmittedFn>,
}

impl EmittedClass {
    fn self_type(&self) -> &str {
        self.name.declared()
    }

    fn fields(&self) -> &[EmittedField] {
        match &self.shape {
            EmittedShape::Fields(fields) => fields,
            EmittedShape::AliasWrapper(value) => std::slice::from_ref(value),
            EmittedShape::Opaque | EmittedShape::Carried => &[],
        }
    }
}

fn emit_class(
    pool: &SymbolPool,
    names: &CppNames,
    name: &Name,
    class_def: &Class,
    emitted_types: &BTreeSet<Name>,
    boxed: &BTreeSet<Name>,
) -> Result<Option<EmittedClass>, String> {
    let (shape, properties) = match class_form(class_def) {
        ClassForm::Fields(properties) => {
            let mut fields = Vec::new();
            for prop in properties {
                match translate_ty(pool, names, &prop.ty, emitted_types, boxed) {
                    Translated::Cpp(ty) => {
                        fields.push(EmittedField {
                            name: names
                                .get(&NameRequest::new(
                                    BamlFqn::member(name, prop.name.as_str()),
                                    CppNameKind::Field,
                                ))
                                .clone(),
                            ty,
                        });
                    }
                    Translated::NotYet => return Ok(None),
                    Translated::Unsupported(reason) => {
                        return Err(format!("field `{}`: {reason}", prop.name));
                    }
                }
            }
            (EmittedShape::Fields(fields), properties)
        }
        ClassForm::Opaque => (EmittedShape::Opaque, &[][..]),
        ClassForm::Carried => (EmittedShape::Carried, &[][..]),
        ClassForm::Proxied => {
            return Err("crosses as the runtime's proxy type, never as a struct".to_string());
        }
        ClassForm::Handle => {
            return Err("crosses as the runtime's handle type, never as a struct".to_string());
        }
    };
    if boxed.is_empty() {
        for method in class_def
            .static_methods
            .iter()
            .chain(&class_def.instance_methods)
        {
            for arg in method.arguments.iter().filter(|a| a.default.is_some()) {
                if let Translated::NotYet = translate_ty(pool, names, &arg.ty, emitted_types, boxed)
                {
                    return Ok(None);
                }
            }
        }
    }
    Ok(Some(EmittedClass {
        pool_name: name.clone(),
        ns: allocated_namespace(names, name),
        name: names
            .get(&NameRequest::new(BamlFqn::symbol(name), CppNameKind::Class))
            .clone(),
        doc: compose_doc(
            class_def.docstring.as_ref(),
            "Attributes:",
            &properties
                .iter()
                .map(|p| (p.name.to_string(), p.docstring.clone()))
                .collect::<Vec<_>>(),
        ),
        shape,
        static_methods: Vec::new(),
        instance_methods: Vec::new(),
    }))
}

fn emit_alias_wrapper(
    pool: &SymbolPool,
    names: &CppNames,
    name: &Name,
    alias: &baml_sdkgen_types::TypeAlias,
    emitted_types: &BTreeSet<Name>,
    boxed: &BTreeSet<Name>,
) -> Result<Option<EmittedClass>, String> {
    let inner = match translate_ty(pool, names, &alias.resolves_to, emitted_types, boxed) {
        Translated::Cpp(ty) => ty,
        Translated::NotYet => return Ok(None),
        Translated::Unsupported(reason) => {
            return Err(format!("aliased type: {reason}"));
        }
    };
    Ok(Some(EmittedClass {
        pool_name: name.clone(),
        ns: allocated_namespace(names, name),
        name: names
            .get(&NameRequest::new(BamlFqn::symbol(name), CppNameKind::Class))
            .clone(),
        doc: None,
        shape: EmittedShape::AliasWrapper(EmittedField {
            name: names.get(&alias_value_field_request(name)).clone(),
            ty: inner,
        }),
        static_methods: Vec::new(),
        instance_methods: Vec::new(),
    }))
}

enum EmittedType {
    Class(EmittedClass),
    Using(EmittedUsing),
}

struct EmittedUsing {
    pool_name: Name,
    ns: Vec<String>,
    name: CppName,
    target: String,
}

fn emit_alias_using(
    pool: &SymbolPool,
    names: &CppNames,
    name: &Name,
    alias: &baml_sdkgen_types::TypeAlias,
    emitted_types: &BTreeSet<Name>,
    boxed: &BTreeSet<Name>,
) -> Result<Option<EmittedUsing>, String> {
    let target = match translate_ty(pool, names, &alias.resolves_to, emitted_types, boxed) {
        Translated::Cpp(ty) => ty,
        Translated::NotYet => return Ok(None),
        Translated::Unsupported(reason) => {
            return Err(format!("aliased type: {reason}"));
        }
    };
    Ok(Some(EmittedUsing {
        pool_name: name.clone(),
        ns: allocated_namespace(names, name),
        name: names
            .get(&NameRequest::new(
                BamlFqn::symbol(name),
                CppNameKind::TypeAlias,
            ))
            .clone(),
        target,
    }))
}

struct EmittedParam {
    name: CppName,
    ty: String,
    callable: Option<EmittedCallable>,
}

struct EmittedCallable {
    names: Vec<String>,
    throws: String,
}

struct EmittedOptParam {
    name: CppName,
    ty: String,
    setter: CppName,
}

struct EmittedFn {
    name: CppName,
    async_name: CppName,
    call_fqn: String,
    ret: String,
    params: Vec<EmittedParam>,
    opt_params: Vec<EmittedOptParam>,
    opts_name: Option<CppName>,
    doc: Option<String>,
    raises: Vec<String>,
    thrown: Option<String>,
}

fn emit_callable(
    pool: &SymbolPool,
    names: &CppNames,
    fqn: &BamlFqn,
    kind: CppNameKind,
    function: &Function,
    emitted_types: &BTreeSet<Name>,
) -> Result<EmittedFn, String> {
    let name = names.get(&NameRequest::new(fqn.clone(), kind)).clone();

    let mut params = Vec::new();
    let mut opt_params = Vec::new();
    for arg in function.arguments.iter().filter(|arg| !arg.injected) {
        let mut callable = None;
        let ty = if let Ty::Function {
            params: callable_params,
            ret,
            throws,
        } = &arg.ty
        {
            if arg.default.is_some() {
                return Err(format!(
                    "optional argument `{}` has a callable type (unsupported)",
                    arg.name
                ));
            }
            let callable_throws = match throws.as_ref() {
                Ty::TypeVar(param) if is_synthetic_effect_param(param.name()) => {
                    "::baml::detail::unknown_baml_ty()".to_string()
                }
                Ty::Never => "::baml::detail::never_baml_ty()".to_string(),
                other => match translate_ty(pool, names, other, emitted_types, &BTreeSet::new()) {
                    Translated::Cpp(ty) => format!("::baml::codec<{ty}>::baml_ty()"),
                    Translated::NotYet | Translated::Unsupported(_) => {
                        return Err(format!(
                            "argument `{}` has unsupported throws type {other}",
                            arg.name
                        ));
                    }
                },
            };
            match translate_callable_ty(pool, names, callable_params, ret, emitted_types) {
                Ok((ty, wire_names)) => {
                    callable = Some(EmittedCallable {
                        names: wire_names,
                        throws: callable_throws,
                    });
                    ty
                }
                Err(reason) => {
                    return Err(format!(
                        "argument `{}` has unsupported type {} ({reason})",
                        arg.name, arg.ty
                    ));
                }
            }
        } else {
            match translate_ty(pool, names, &arg.ty, emitted_types, &BTreeSet::new()) {
                Translated::Cpp(ty) => ty,
                Translated::NotYet | Translated::Unsupported(_) => {
                    return Err(format!(
                        "argument `{}` has unsupported type {}",
                        arg.name, arg.ty
                    ));
                }
            }
        };
        let param_name = names
            .get(&NameRequest::new(
                fqn.child(arg.name.as_str()),
                CppNameKind::Parameter,
            ))
            .clone();
        if arg.default.is_some() {
            opt_params.push(EmittedOptParam {
                name: param_name,
                ty,
                setter: names.get(&setter_request(fqn, arg.name.as_str())).clone(),
            });
        } else {
            params.push(EmittedParam {
                name: param_name,
                ty,
                callable,
            });
        }
    }
    let ret = match &function.return_type {
        ret if ret.is_unit() => "void".to_string(),
        Ty::Function { params, ret, .. } => {
            translate_received_function_ty(pool, names, params, ret, emitted_types).map_err(
                |reason| {
                    format!(
                        "unsupported return type {} ({reason})",
                        function.return_type
                    )
                },
            )?
        }
        return_type => {
            match translate_ty(pool, names, return_type, emitted_types, &BTreeSet::new()) {
                Translated::Cpp(ty) => ty,
                Translated::NotYet | Translated::Unsupported(_) => {
                    return Err(format!("unsupported return type {}", function.return_type));
                }
            }
        }
    };

    let raises = match &function.throws {
        None => Vec::new(),
        Some(Ty::Union(items)) => items.iter().map(unqualified_leaf_name).collect(),
        Some(ty) => vec![unqualified_leaf_name(ty)],
    };

    let thrown = function.throws.as_ref().and_then(|ty| {
        match translate_ty(pool, names, ty, emitted_types, &BTreeSet::new()) {
            Translated::Cpp(t) => {
                if t.starts_with("::baml::variant<") {
                    Some(t)
                } else {
                    Some(format!("::baml::variant<{t}>"))
                }
            }
            Translated::NotYet | Translated::Unsupported(_) => None,
        }
    });

    let opts_name = if opt_params.is_empty() {
        None
    } else {
        Some(names.get(&opts_request(fqn, function)).clone())
    };

    let call_fqn = if kind == CppNameKind::Method {
        let member = fqn.members.last().expect("method identity has a member");
        format!("{}.{member}", name.wire())
    } else {
        name.wire().to_string()
    };

    Ok(EmittedFn {
        call_fqn,
        name,
        async_name: names.get(&async_request(fqn, function)).clone(),
        ret,
        params,
        opt_params,
        opts_name,
        doc: function.docstring.clone(),
        raises,
        thrown,
    })
}

fn translate_callable_ty(
    pool: &SymbolPool,
    names: &CppNames,
    callable_params: &[CallableParam],
    ret: &Ty,
    emitted_types: &BTreeSet<Name>,
) -> Result<(String, Vec<String>), String> {
    let mut slots = Vec::new();
    let mut wire_names = Vec::new();
    for p in callable_params {
        let slot = if let Ty::Function { params, ret, .. } = &p.ty {
            translate_received_function_ty(pool, names, params, ret, emitted_types)
                .map_err(|reason| format!("callable param type {} ({reason})", p.ty))?
        } else {
            match translate_ty(pool, names, &p.ty, emitted_types, &BTreeSet::new()) {
                Translated::Cpp(t) => t,
                Translated::NotYet | Translated::Unsupported(_) => {
                    return Err(format!("callable param type {}", p.ty));
                }
            }
        };
        slots.push(match p.mode {
            CodegenFunctionParamMode::Required => slot,
            CodegenFunctionParamMode::Optional => format!("::baml::arg<{slot}>"),
        });
        wire_names.push(
            p.name
                .as_ref()
                .map(|n| n.as_str().to_string())
                .unwrap_or_default(),
        );
    }
    let ret_ty = if ret.is_unit() {
        "void".to_string()
    } else {
        match translate_ty(pool, names, ret, emitted_types, &BTreeSet::new()) {
            Translated::Cpp(t) => t,
            Translated::NotYet | Translated::Unsupported(_) => {
                return Err(format!("callable return type {ret}"));
            }
        }
    };
    Ok((
        format!("std::function<{ret_ty}({})>", slots.join(", ")),
        wire_names,
    ))
}

fn translate_received_function_ty(
    pool: &SymbolPool,
    names: &CppNames,
    params: &[CallableParam],
    ret: &Ty,
    emitted_types: &BTreeSet<Name>,
) -> Result<String, String> {
    let mut slots = Vec::with_capacity(params.len());
    for p in params {
        match p.mode {
            CodegenFunctionParamMode::Required => {}
            CodegenFunctionParamMode::Optional => {
                return Err(format!("optional parameter of type {}", p.ty));
            }
        }
        match translate_ty(pool, names, &p.ty, emitted_types, &BTreeSet::new()) {
            Translated::Cpp(t) => slots.push(t),
            Translated::NotYet | Translated::Unsupported(_) => {
                return Err(format!("parameter type {}", p.ty));
            }
        }
    }
    let ret_ty = if ret.is_unit() {
        "void".to_string()
    } else {
        match translate_ty(pool, names, ret, emitted_types, &BTreeSet::new()) {
            Translated::Cpp(t) => t,
            Translated::NotYet | Translated::Unsupported(_) => {
                return Err(format!("return type {ret}"));
            }
        }
    };
    Ok(format!("::baml::function<{ret_ty}({})>", slots.join(", ")))
}

fn unqualified_leaf_name(ty: &Ty) -> String {
    match ty {
        Ty::Class(name, ..) | Ty::Enum(name) | Ty::TypeAlias(name) => name.name().to_string(),
        other => other.to_string(),
    }
}

fn in_class_declaration_issue(
    pool: &SymbolPool,
    function: &Function,
    complete_types: &BTreeSet<Name>,
) -> Option<String> {
    for arg in &function.arguments {
        if let Some(reason) = undeclared_alias_issue(pool, &arg.ty, complete_types) {
            return Some(format!("argument `{}` {reason}", arg.name));
        }
        if arg.default.is_some()
            && let Some(reason) = incomplete_stored_type_issue(pool, &arg.ty, complete_types)
        {
            return Some(format!("optional argument `{}` {reason}", arg.name));
        }
    }
    if let Some(reason) = undeclared_alias_issue(pool, &function.return_type, complete_types) {
        return Some(format!("return type {reason}"));
    }
    if let Some(throws) = &function.throws {
        if let Some(reason) = undeclared_alias_issue(pool, throws, complete_types) {
            return Some(format!("throws type {reason}"));
        }
    }
    None
}

fn undeclared_alias_issue(
    pool: &SymbolPool,
    ty: &Ty,
    complete_types: &BTreeSet<Name>,
) -> Option<String> {
    match ty {
        Ty::Class(_, args) => args
            .iter()
            .find_map(|arg| undeclared_alias_issue(pool, arg, complete_types)),
        Ty::TypeAlias(name) => {
            let forward_declarable = matches!(
                pool.get(name),
                Some(Symbol::TypeAlias(alias)) if alias.recursive
            );
            if !complete_types.contains(name) && !forward_declarable {
                Some(format!("references alias `{name}` before its declaration"))
            } else {
                None
            }
        }
        Ty::List(item) => undeclared_alias_issue(pool, item, complete_types),
        Ty::Map { key, value, .. } => undeclared_alias_issue(pool, key, complete_types)
            .or_else(|| undeclared_alias_issue(pool, value, complete_types)),
        Ty::Union(items) | Ty::Tuple(items) => items
            .iter()
            .find_map(|item| undeclared_alias_issue(pool, item, complete_types)),
        Ty::Function {
            params,
            ret,
            throws,
            ..
        } => params
            .iter()
            .find_map(|param| undeclared_alias_issue(pool, &param.ty, complete_types))
            .or_else(|| undeclared_alias_issue(pool, ret, complete_types))
            .or_else(|| undeclared_alias_issue(pool, throws, complete_types)),
        Ty::Future(value, throws) => undeclared_alias_issue(pool, value, complete_types)
            .or_else(|| undeclared_alias_issue(pool, throws, complete_types)),
        _ => None,
    }
}

fn incomplete_stored_type_issue(
    pool: &SymbolPool,
    ty: &Ty,
    complete_types: &BTreeSet<Name>,
) -> Option<String> {
    match ty {
        Ty::Class(name, _) if !complete_types.contains(name) && !is_host_value(pool, name) => {
            Some(format!("stores incomplete class `{name}`"))
        }
        Ty::TypeAlias(name)
            if matches!(
                pool.get(name),
                Some(Symbol::TypeAlias(alias)) if alias.recursive
            ) && !complete_types.contains(name) =>
        {
            Some(format!("stores incomplete recursive alias `{name}`"))
        }
        Ty::List(item) => incomplete_stored_type_issue(pool, item, complete_types),
        Ty::Map { key, value, .. } => incomplete_stored_type_issue(pool, key, complete_types)
            .or_else(|| incomplete_stored_type_issue(pool, value, complete_types)),
        Ty::Union(items) => items
            .iter()
            .filter(|item| !matches!(item, Ty::Null))
            .find_map(|item| incomplete_stored_type_issue(pool, item, complete_types)),
        Ty::Tuple(items) => items
            .iter()
            .find_map(|item| incomplete_stored_type_issue(pool, item, complete_types)),
        _ => None,
    }
}

enum Translated {
    Cpp(String),
    NotYet,
    Unsupported(String),
}

fn translate_ty(
    pool: &SymbolPool,
    names: &CppNames,
    ty: &Ty,
    emitted_types: &BTreeSet<Name>,
    boxed: &BTreeSet<Name>,
) -> Translated {
    let translated = match ty {
        Ty::Int => "int64_t".to_string(),
        Ty::Float => "double".to_string(),
        Ty::String => "std::string".to_string(),
        Ty::Bool => "bool".to_string(),
        Ty::Null => "std::monostate".to_string(),
        Ty::Uint8Array => "std::vector<uint8_t>".to_string(),
        Ty::Bigint => "::baml::bigint".to_string(),
        Ty::Media(kind) => media_cpp_type(*kind).to_string(),
        Ty::Literal(lit, ..) => {
            match lit {
                baml_base::Literal::Int(v) => format!("::baml::lit<{}>", lit_int_spelling(*v)),
                baml_base::Literal::Bigint(_) => "::baml::bigint".to_string(),
                baml_base::Literal::Float(_) => "double".to_string(),
                baml_base::Literal::String(s) => {
                    let chars: Vec<String> = s.bytes().map(lit_char_spelling).collect();
                    format!("::baml::lit<{}>", chars.join(", "))
                }
                baml_base::Literal::Bool(b) => format!("::baml::lit<{b}>"),
            }
        }
        Ty::TypeVar(name) => {
            return Translated::Unsupported(format!("TypeVar {name} (generics post-step-8)"));
        }
        Ty::TypeAlias(name) => {
            let Some(Symbol::TypeAlias(alias)) = pool.get(name) else {
                return Translated::Unsupported(format!("unresolved alias {name}"));
            };
            if alias.recursive {
                let base = if boxed.contains(name) || emitted_types.contains(name) {
                    names
                        .get(&NameRequest::new(BamlFqn::symbol(name), CppNameKind::Class))
                        .identifier()
                        .to_string()
                } else {
                    return Translated::NotYet;
                };
                if boxed.contains(name) {
                    return Translated::Cpp(format!("::baml::box<{base}>"));
                }
                return Translated::Cpp(base);
            }
            if !emitted_types.contains(name) {
                return Translated::NotYet;
            }
            return Translated::Cpp(
                names
                    .get(&NameRequest::new(
                        BamlFqn::symbol(name),
                        CppNameKind::TypeAlias,
                    ))
                    .identifier()
                    .to_string(),
            );
        }
        Ty::Enum(name) => {
            return if emitted_types.contains(name) {
                Translated::Cpp(
                    names
                        .get(&NameRequest::new(BamlFqn::symbol(name), CppNameKind::Enum))
                        .identifier()
                        .to_string(),
                )
            } else {
                Translated::NotYet
            };
        }
        Ty::EnumVariant(name, variant) => {
            return if emitted_types.contains(name) {
                let enum_path = names
                    .get(&NameRequest::new(BamlFqn::symbol(name), CppNameKind::Enum))
                    .identifier()
                    .to_string();
                let variant_name = names
                    .get(&NameRequest::new(
                        BamlFqn::member(name, variant.as_str()),
                        CppNameKind::EnumVariant,
                    ))
                    .declared();
                Translated::Cpp(format!("::baml::lit<{enum_path}::{variant_name}>"))
            } else {
                Translated::NotYet
            };
        }
        Ty::Class(name, args) => {
            let Some(Symbol::Class(class_def)) = pool.get(name) else {
                return Translated::Unsupported(format!("unresolved class {name}"));
            };
            let proxied = |proxy: &str| match args.as_ref() {
                [arg] => match translate_ty(pool, names, arg, emitted_types, boxed) {
                    Translated::Cpp(ty) => Translated::Cpp(format!("::baml::{proxy}<{ty}>")),
                    other => other,
                },
                _ => Translated::Unsupported(format!("{name} with {} type arguments", args.len())),
            };
            let carried = |value_type: &str| match args.as_ref() {
                [] => Translated::Cpp(value_type.to_string()),
                _ => Translated::Unsupported(format!("{name} with type arguments")),
            };
            match class_def.crossing {
                ClassCrossing::Prompt => return carried("::baml::prompt"),
                ClassCrossing::Media(kind) => return carried(media_cpp_type(kind.into())),
                ClassCrossing::FunctionSpec => return proxied("function_spec"),
                ClassCrossing::Stream => return proxied("stream"),
                ClassCrossing::HostValue => return carried("::baml::host_value"),
                ClassCrossing::Fields | ClassCrossing::Opaque => {}
            }
            if !args.is_empty() {
                return Translated::Unsupported(
                    "generic class instantiation (post-step-8)".to_string(),
                );
            }
            let base = if boxed.contains(name) || emitted_types.contains(name) {
                names
                    .get(&NameRequest::new(BamlFqn::symbol(name), CppNameKind::Class))
                    .identifier()
                    .to_string()
            } else {
                return Translated::NotYet;
            };
            if boxed.contains(name) {
                return Translated::Cpp(format!("::baml::box<{base}>"));
            }
            return Translated::Cpp(base);
        }
        Ty::List(inner) => match translate_ty(pool, names, inner, emitted_types, boxed) {
            Translated::Cpp(inner) => format!("std::vector<{inner}>"),
            other => return other,
        },
        Ty::Map { key, value, .. } => {
            if !matches!(key.as_ref(), Ty::String) {
                return Translated::Unsupported("non-string map key".to_string());
            }
            match translate_ty(pool, names, value, emitted_types, boxed) {
                Translated::Cpp(value) => format!("std::unordered_map<std::string, {value}>"),
                other => return other,
            }
        }
        Ty::Function { .. } => {
            return Translated::Unsupported("nested callable type".to_string());
        }
        Ty::Union(items) => {
            let non_null: Vec<&Ty> = items.iter().filter(|t| !matches!(t, Ty::Null)).collect();
            let had_null = non_null.len() != items.len();
            let mut alternatives: Vec<String> = Vec::new();
            for item in non_null {
                match translate_ty(pool, names, item, emitted_types, boxed) {
                    Translated::Cpp(alt) => {
                        if !alternatives.contains(&alt) {
                            alternatives.push(alt);
                        }
                    }
                    other => return other,
                }
            }
            alternatives.sort();
            let inner = match alternatives.as_slice() {
                [] => return Translated::Unsupported("empty union".to_string()),
                [single] => single.clone(),
                many => format!("::baml::variant<{}>", many.join(", ")),
            };
            if had_null {
                if let Some(boxed_inner) = inner
                    .strip_prefix("::baml::box<")
                    .and_then(|rest| rest.strip_suffix('>'))
                {
                    format!("::baml::optional_box<{boxed_inner}>")
                } else {
                    format!("std::optional<{inner}>")
                }
            } else {
                inner
            }
        }
        Ty::Tuple(items) => {
            let mut slots = Vec::with_capacity(items.len());
            for item in items {
                match translate_ty(pool, names, item, emitted_types, boxed) {
                    Translated::Cpp(slot) => slots.push(slot),
                    other => return other,
                }
            }
            format!("std::tuple<{}>", slots.join(", "))
        }
        other => return Translated::Unsupported(format!("type {other}")),
    };
    Translated::Cpp(translated)
}

fn media_cpp_type(kind: baml_base::MediaKind) -> &'static str {
    match kind {
        baml_base::MediaKind::Image => "::baml::image",
        baml_base::MediaKind::Audio => "::baml::audio",
        baml_base::MediaKind::Video => "::baml::video",
        baml_base::MediaKind::Pdf => "::baml::pdf",
        baml_base::MediaKind::Generic => "::baml::media",
    }
}

#[derive(Clone, Copy)]
enum RenderPos<'a> {
    Decl,
    Def,
    StaticDecl,
    InstanceDecl,
    StaticDef { class: &'a EmittedClass },
    InstanceDef { class: &'a EmittedClass },
}

#[derive(Clone, Copy)]
enum FnVariant {
    Sync,
    Async,
}

const FN_VARIANTS: [FnVariant; 2] = [FnVariant::Sync, FnVariant::Async];

fn future_ret(f: &EmittedFn) -> String {
    match &f.thrown {
        Some(u) => format!("::baml::future<{}, {}>", f.ret, u),
        None => format!("::baml::future<{}>", f.ret),
    }
}

fn push_doc(buf: &mut String, indent: &str, doc: Option<&String>, raises: &[String]) {
    if let Some(doc) = doc {
        for line in doc.lines() {
            if line.is_empty() {
                let _ = writeln!(buf, "{indent}///");
            } else {
                let _ = writeln!(buf, "{indent}/// {line}");
            }
        }
    }
    if !raises.is_empty() {
        let _ = writeln!(buf, "{indent}/// Raises: {}", raises.join(", "));
    }
}

fn open_namespaces(buf: &mut String, ns: &[String]) {
    for seg in ns {
        let _ = writeln!(buf, "namespace {seg} {{");
    }
}

fn close_namespaces(buf: &mut String, ns: &[String]) {
    for seg in ns.iter().rev() {
        let _ = writeln!(buf, "}}  // namespace {seg}");
    }
}

fn by_value_or_cref(ty: &str) -> String {
    if ty.starts_with("::baml::lit<") {
        return ty.to_string();
    }
    match ty {
        "int64_t" | "double" | "bool" | "std::monostate" => ty.to_string(),
        _ => format!("const {ty}&"),
    }
}

fn lit_char_spelling(b: u8) -> String {
    match b {
        b'\'' => "'\\''".to_string(),
        b'\\' => "'\\\\'".to_string(),
        b'\n' => "'\\n'".to_string(),
        b'\r' => "'\\r'".to_string(),
        b'\t' => "'\\t'".to_string(),
        0x20..=0x7e => format!("'{}'", b as char),
        _ => format!("'\\x{b:02x}'"),
    }
}

fn lit_int_spelling(v: i64) -> String {
    if v == i64::MIN {
        return "int64_t{-9223372036854775807 - 1}".to_string();
    }
    format!("int64_t{{{v}}}")
}

fn signature(f: &EmittedFn, pos: RenderPos, variant: FnVariant) -> String {
    let mut params: Vec<String> = f
        .params
        .iter()
        .map(|p| format!("{} {}", by_value_or_cref(&p.ty), p.name.declared()))
        .collect();
    if let Some(opts_name) = &f.opts_name {
        let default = match pos {
            RenderPos::Def | RenderPos::StaticDef { .. } | RenderPos::InstanceDef { .. } => "",
            RenderPos::Decl | RenderPos::StaticDecl | RenderPos::InstanceDecl => " = {}",
        };
        let opts_ty = match pos {
            RenderPos::StaticDef { class } | RenderPos::InstanceDef { class } => {
                format!("{}::{}", class.self_type(), opts_name.declared())
            }
            _ => opts_name.declared().to_string(),
        };
        params.push(format!(
            "{opts_ty} {opts}{default}",
            opts = GeneratorIdent::OptsParam.token()
        ));
    }
    let controls_default = match pos {
        RenderPos::Def | RenderPos::StaticDef { .. } | RenderPos::InstanceDef { .. } => "",
        _ => " = {}",
    };
    params.push(format!(
        "const ::baml_sdk::baml_options& {}{controls_default}",
        GeneratorIdent::BamlParam.token()
    ));
    let (ret, name) = match variant {
        FnVariant::Sync => (f.ret.clone(), f.name.declared()),
        FnVariant::Async => (future_ret(f), f.async_name.declared()),
    };
    let prefix = match pos {
        RenderPos::StaticDecl => "static ",
        _ => "",
    };
    let owner = match pos {
        RenderPos::StaticDef { class } | RenderPos::InstanceDef { class } => {
            format!("{}::", class.self_type())
        }
        _ => String::new(),
    };
    let constness = match pos {
        RenderPos::InstanceDecl | RenderPos::InstanceDef { .. } => " const",
        _ => "",
    };
    format!(
        "{prefix}{ret} {owner}{name}({params}){constness}",
        params = params.join(", ")
    )
}

fn render_opts_struct(buf: &mut String, indent: &str, f: &EmittedFn) {
    let Some(opts_name) = &f.opts_name else {
        return;
    };
    let opts_name = opts_name.declared();
    let _ = writeln!(buf, "{indent}struct {opts_name} {{");
    for p in &f.opt_params {
        let name = p.name.declared();
        let arg_ty = format!("::baml::arg<{}>", p.ty);
        let _ = writeln!(buf, "{indent}  {arg_ty} {name};");
        let _ = writeln!(
            buf,
            "{indent}  {opts_name}& {setter}({arg_ty} {value}) {{\n\
             {indent}    {name} = std::move({value});\n\
             {indent}    return *this;\n\
             {indent}  }}",
            setter = p.setter.declared(),
            value = naming::GeneratorIdent::SetterValueParam.token()
        );
    }
    let _ = writeln!(buf, "{indent}}};");
}

fn render_body(
    buf: &mut String,
    indent: &str,
    f: &EmittedFn,
    variant: FnVariant,
    self_type: Option<&str>,
) {
    let args = GeneratorIdent::ArgsLocal.token();
    let w = GeneratorIdent::WriterParam.token();
    let opts = GeneratorIdent::OptsParam.token();
    let _ = writeln!(
        buf,
        "{indent}::baml_sdk::{detail}::{ensure}();",
        detail = GeneratorIdent::DetailNamespace.token(),
        ensure = GeneratorIdent::EnsureRuntime.token()
    );
    if f.call_fqn == "trace.current_context" {
        match variant {
            FnVariant::Sync => {
                let _ = writeln!(
                    buf,
                    "{indent}(void)baml; return ::baml::codec<{}>::decode(::baml::detail::current_trace_context());",
                    f.ret
                );
                return;
            }
            FnVariant::Async => {
                let _ = writeln!(
                    buf,
                    "{indent}(void)baml; return ::baml::detail::current_context_future<{}>();",
                    f.ret
                );
                return;
            }
        }
    }
    let _ = writeln!(buf, "{indent}::baml::detail::args_encoder {args}(baml);");
    if let Some(self_type) = self_type {
        let _ = writeln!(
            buf,
            "{indent}{args}.add_arg(\"self\", [&](::baml::detail::pb::InboundValue& {w}) {{ \
             ::baml::codec<{self_type}>::encode({w}, *this); }});",
        );
    }
    for p in &f.params {
        if let Some(callable) = &p.callable {
            let names_array = callable
                .names
                .iter()
                .map(|n| format!("std::string(\"{n}\")"))
                .collect::<Vec<_>>()
                .join(", ");
            let throws = &callable.throws;
            let _ = writeln!(
                buf,
                "{indent}{args}.add_arg(\"{wire}\", [&](::baml::detail::pb::InboundValue& {w}) {{ \
                 ::baml::detail::encode_callable({w}, {value}, \
                 std::array<std::string, {n}>{{{{{names_array}}}}}, {throws}); }});",
                wire = p.name.wire(),
                value = p.name.identifier(),
                n = callable.names.len(),
            );
            continue;
        }
        let _ = writeln!(
            buf,
            "{indent}{args}.add_arg(\"{wire}\", [&](::baml::detail::pb::InboundValue& {w}) {{ \
             ::baml::codec<{ty}>::encode({w}, {value}); }});",
            wire = p.name.wire(),
            ty = p.ty,
            value = p.name.identifier()
        );
    }
    for p in &f.opt_params {
        let field = p.name.identifier();
        let _ = writeln!(
            buf,
            "{indent}if ({opts}.{field}.is_set()) {{\n{indent}  \
             {args}.add_arg(\"{wire}\", [&](::baml::detail::pb::InboundValue& {w}) {{ \
             ::baml::codec<{ty}>::encode({w}, {opts}.{field}.value()); }});\n{indent}}}",
            wire = p.name.wire(),
            ty = p.ty
        );
    }
    let thrown = match &f.thrown {
        Some(u) => format!(", {u}"),
        None => String::new(),
    };
    let driver = match variant {
        FnVariant::Sync => "call_sync",
        FnVariant::Async => "start_call",
    };
    let _ = writeln!(
        buf,
        "{indent}return ::baml::detail::{driver}<{ret}{thrown}>(\"{fqn}\", \
         std::move({args}));",
        ret = f.ret,
        fqn = f.call_fqn,
    );
}
fn render_header(
    enums: &[EmittedEnum],
    types: &[EmittedType],
    fns_by_namespace: &BTreeMap<Vec<String>, Vec<EmittedFn>>,
    skipped: &[String],
) -> String {
    let mut buf = String::new();
    buf.push_str(
        "// Generated by sdkgen_cpp - do not edit.\n\
         #ifndef BAML_SDK_H_\n\
         #define BAML_SDK_H_\n\n\
         #include <array>\n\
         #include <cstdint>\n\
         #include <functional>\n\
         #include <unordered_map>\n\
         #include <optional>\n\
         #include <string>\n\
         #include <tuple>\n\
         #include <utility>\n\
         #include <variant>\n\
         #include <vector>\n\n\
         #include <baml/baml.h>\n\n\
         namespace baml_sdk {\n\n",
    );
    let detail = GeneratorIdent::DetailNamespace.token();
    let _ = writeln!(buf, "namespace {detail} {{");
    buf.push_str(
        "// Lazily initializes the process-global runtime from the embedded\n\
         // BAML sources (see src/_inlinedbaml.cc). Every binding calls this.\n",
    );
    let _ = writeln!(buf, "void {}();", GeneratorIdent::EnsureRuntime.token());
    let _ = writeln!(buf, "}}  // namespace {detail}");

    let classes: Vec<&EmittedClass> = types
        .iter()
        .filter_map(|t| match t {
            EmittedType::Class(c) => Some(c),
            EmittedType::Using(_) => None,
        })
        .collect();
    if !classes.is_empty() {
        buf.push('\n');
        for c in &classes {
            open_namespaces(&mut buf, &c.ns);
            let _ = writeln!(buf, "struct {};", c.name.declared());
            close_namespaces(&mut buf, &c.ns);
        }
    }

    render_invocation_declarations(&mut buf, &classes);

    for e in enums {
        buf.push('\n');
        open_namespaces(&mut buf, &e.ns);
        push_doc(&mut buf, "", e.doc.as_ref(), &[]);
        buf.push_str("// Enumerator values: FNV-1a-64 of the wire value (reorder-stable).\n");
        let _ = writeln!(buf, "enum class {} : uint64_t {{", e.name.declared());
        let mut seen: HashMap<u64, &str> = HashMap::new();
        for (variant, value) in &e.variants {
            let hash = naming::fnv1a64(value);
            if let Some(other) = seen.insert(hash, value) {
                panic!(
                    "enum {}: FNV-1a-64 collision between variant values \
                     '{other}' and '{value}'",
                    e.name.wire()
                );
            }
            let _ = writeln!(buf, "  {} = 0x{hash:016x}ULL,", variant.declared());
        }
        buf.push_str("};\n");
        close_namespaces(&mut buf, &e.ns);
    }

    for t in types {
        let c = match t {
            EmittedType::Class(c) => c,
            EmittedType::Using(u) => {
                buf.push('\n');
                open_namespaces(&mut buf, &u.ns);
                let _ = writeln!(buf, "using {} = {};", u.name.declared(), u.target);
                close_namespaces(&mut buf, &u.ns);
                continue;
            }
        };
        buf.push('\n');
        open_namespaces(&mut buf, &c.ns);
        push_doc(&mut buf, "", c.doc.as_ref(), &[]);
        let _ = writeln!(buf, "struct {} {{", c.name.declared());
        for field in c.fields() {
            let _ = writeln!(buf, "  {} {};", field.ty, field.name.declared());
        }
        for f in c.static_methods.iter().chain(&c.instance_methods) {
            render_opts_struct(&mut buf, "  ", f);
        }
        for (methods, decl_pos) in [
            (&c.static_methods, RenderPos::StaticDecl),
            (&c.instance_methods, RenderPos::InstanceDecl),
        ] {
            for f in methods {
                for variant in FN_VARIANTS {
                    push_doc(&mut buf, "  ", f.doc.as_ref(), &f.raises);
                    let _ = writeln!(buf, "  {};", signature(f, decl_pos, variant));
                }
            }
        }
        let state = GeneratorIdent::OpaqueState.token();
        let eq_expr = match &c.shape {
            EmittedShape::Fields(_) | EmittedShape::AliasWrapper(_) => {
                let eq_terms: Vec<String> = c
                    .fields()
                    .iter()
                    .map(|field| {
                        let n = field.name.identifier();
                        format!("a.{n} == b.{n}")
                    })
                    .collect();
                Some(if eq_terms.is_empty() {
                    "true".to_string()
                } else {
                    eq_terms.join(" && ")
                })
            }
            EmittedShape::Opaque => Some(format!(
                "a.{state} && b.{state} ? a.{state}->key == b.{state}->key \
                 : a.{state} == b.{state}"
            )),
            EmittedShape::Carried => None,
        };
        if let Some(eq_expr) = eq_expr {
            let _ = writeln!(
                buf,
                "  friend bool operator==(const {n}& a, const {n}& b) {{\n    \
                 return {eq_expr};\n  }}\n  \
                 friend bool operator!=(const {n}& a, const {n}& b) {{ return !(a == b); }}",
                n = c.name.declared()
            );
        }
        match &c.shape {
            EmittedShape::Fields(_) | EmittedShape::AliasWrapper(_) => {}
            EmittedShape::Opaque => {
                let _ = writeln!(
                    buf,
                    " private:\n  \
                     explicit {n}(std::shared_ptr<::baml::detail::capability_state> {state}) \
                     : {state}(std::move({state})) {{}}\n  \
                     std::shared_ptr<::baml::detail::capability_state> {state};\n  \
                     friend struct ::baml::codec<{n}>;",
                    n = c.name.declared()
                );
            }
            EmittedShape::Carried => {
                let _ = writeln!(buf, "  {}() = delete;", c.name.declared());
            }
        }
        buf.push_str("};\n");
        close_namespaces(&mut buf, &c.ns);
    }

    for (ns, fns) in fns_by_namespace {
        buf.push('\n');
        open_namespaces(&mut buf, ns);
        for f in fns {
            render_opts_struct(&mut buf, "", f);
            for variant in FN_VARIANTS {
                push_doc(&mut buf, "", f.doc.as_ref(), &f.raises);
                let _ = writeln!(buf, "{};", signature(f, RenderPos::Decl, variant));
            }
        }
        close_namespaces(&mut buf, ns);
    }

    buf.push_str("\n}  // namespace baml_sdk\n");

    render_codecs(&mut buf, enums, &classes);

    render_invocation_definitions(&mut buf, &classes);

    if !skipped.is_empty() {
        buf.push_str("\n// Symbols not yet emitted by this sdkgen_cpp slice:\n");
        for line in skipped {
            let _ = writeln!(buf, "//   {line}");
        }
    }
    buf.push_str("\n#endif  // BAML_SDK_H_\n");
    buf
}

fn control_class<'a>(classes: &'a [&EmittedClass], wire: &str) -> Option<&'a EmittedClass> {
    classes
        .iter()
        .copied()
        .find(|class| class.name.wire().to_string() == wire)
}
fn render_invocation_declarations(buf: &mut String, classes: &[&EmittedClass]) {
    let (Some(options), Some(reserved), Some(cancel)) = (
        control_class(classes, "trace.Options"),
        control_class(classes, "trace.ReservedSpan"),
        control_class(classes, "baml.spawn.CancelToken"),
    ) else {
        buf.push_str("using baml_options = ::baml::invocation_options;\n");
        return;
    };
    let _ = writeln!(
        buf,
        "class baml_options : public ::baml::invocation_options {{ public: baml_options() = default; baml_options trace(std::variant<{}, {}>) const; baml_options cancel({}) const; baml_options timeout_ms(int64_t timeout) const {{ auto copy = *this; copy.timeout = timeout; return copy; }} }};",
        options.name.identifier(),
        reserved.name.identifier(),
        cancel.name.identifier()
    );
}
fn render_invocation_definitions(buf: &mut String, classes: &[&EmittedClass]) {
    let (Some(options), Some(reserved), Some(cancel)) = (
        control_class(classes, "trace.Options"),
        control_class(classes, "trace.ReservedSpan"),
        control_class(classes, "baml.spawn.CancelToken"),
    ) else {
        return;
    };
    let token = cancel.name.identifier();
    let trace_ns = options.ns.join("::");
    let _ = writeln!(
        buf,
        "namespace baml_sdk {{ namespace trace = ::baml_sdk::{trace_ns}; }}"
    );
    buf.push_str("namespace baml_sdk { using target = ::baml::target; using arguments = ::baml::arguments; using type_bindings = ::baml::type_bindings; using value = ::baml::value; inline ::baml::future<value> invoke_async(const target& target, const arguments& args, const type_bindings& types, const baml_options& baml = {}) { detail::ensure_runtime(); return ::baml::invoke_async(target, args, types, baml); } inline value invoke(const target& target, const arguments& args, const type_bindings& types, const baml_options& baml = {}) { detail::ensure_runtime(); return ::baml::invoke(target, args, types, baml); } }\n");
    let _ = writeln!(
        buf,
        "namespace baml_sdk {{\ninline baml_options baml_options::trace(std::variant<{}, {}> selection) const {{ auto copy = *this; copy.trace_key = [selection = std::move(selection)] {{ return std::visit([](const auto& value) {{ return ::baml::codec<std::decay_t<decltype(value)>>::reference_key(value); }}, selection); }}; return copy; }}\ninline baml_options baml_options::cancel({token} token) const {{ auto copy = *this; copy.encode_cancel = [token = std::move(token)](::baml::detail::pb::InboundValue& out) {{ ::baml::codec<{token}>::encode(out, token); }}; return copy; }}\nnamespace invocation {{\nclass Invocation {{ public: explicit Invocation(std::shared_ptr<::baml::detail::invocation_state> state) : state_(std::move(state)) {{}} {token} cancel() const {{ return ::baml::codec<{token}>::decode(::baml::detail::clone_control_value(state_->cancel)); }} template <typename Body> decltype(auto) run(Body&& body) const {{ struct restore {{ std::shared_ptr<::baml::detail::invocation_state> prior; ~restore() {{ ::baml::detail::current_invocation_state = std::move(prior); }} }} guard{{::baml::detail::current_invocation_state}}; ::baml::detail::current_invocation_state = state_; return std::forward<Body>(body)(); }} private: std::shared_ptr<::baml::detail::invocation_state> state_; }};\ninline std::optional<Invocation> current() {{ auto state = ::baml::detail::current_invocation_state; if (!state) return std::nullopt; return Invocation(std::move(state)); }}\n}} }}",
        options.name.identifier(),
        reserved.name.identifier(),
    );
}

fn render_codecs(buf: &mut String, enums: &[EmittedEnum], classes: &[&EmittedClass]) {
    buf.push_str("\nnamespace baml {\n");

    for e in enums {
        let q = e.name.identifier();
        let fqn = e.name.wire();
        let _ = writeln!(
            buf,
            "\ntemplate <>\nstruct codec<{q}> {{\n  \
             static detail::pb::BamlTy baml_ty() {{\n    \
             detail::pb::BamlTy ty;\n    \
             ty.mutable_enum_()->set_name(\"{fqn}\");\n    \
             return ty;\n  }}\n  \
             static void encode(detail::pb::InboundValue& value_msg, {q} v) {{\n    \
             auto* e = value_msg.mutable_enum_value();\n    \
             e->set_name(\"{fqn}\");\n    \
             e->set_value(ToWire(v));\n  }}\n  \
             static {q} decode(const detail::pb::BamlOutboundValue& raw) {{\n    \
             const auto& v = detail::unwrap(raw);\n    \
             if (v.value_case() != detail::pb::BamlOutboundValue::kEnumValue ||\n      \
             (!v.enum_value().name().empty() &&\n       \
             v.enum_value().name() != \"{fqn}\")) {{\n      \
             detail::kind_mismatch(\"enum {fqn}\", v);\n    }}\n    \
             return FromWire(v.enum_value().value());\n  }}",
        );
        buf.push_str("  static const char* ToWire(");
        let _ = write!(buf, "{q} v) {{\n    switch (v) {{\n");
        for (variant, value) in &e.variants {
            let _ = writeln!(
                buf,
                "      case {q}::{variant}: return \"{value}\";",
                variant = variant.declared()
            );
        }
        buf.push_str("    }\n    throw error(\"invalid enum value\");\n  }\n");
        let _ = writeln!(buf, "  static {q} FromWire(const std::string& value) {{");
        for (variant, value) in &e.variants {
            let _ = writeln!(
                buf,
                "    if (value == \"{value}\") return {q}::{variant};",
                variant = variant.declared()
            );
        }
        let _ = writeln!(
            buf,
            "    throw error(\"unknown variant '\" + value + \"' for enum {fqn}\");\n  \
             }}\n}};",
        );
    }

    for c in classes {
        let q = c.name.identifier();

        let fields = match &c.shape {
            EmittedShape::Fields(fields) => fields,
            EmittedShape::AliasWrapper(value) => {
                let inner = &value.ty;
                let field = value.name.identifier();
                let fqn = c.name.wire();
                buf.push_str("\ntemplate <>\n");
                let _ = writeln!(
                    buf,
                    "struct codec<{q}> {{\n  \
                     static detail::pb::BamlTy baml_ty() {{\n    \
                       detail::pb::BamlTy ty;\n    \
                       ty.mutable_type_alias()->set_name(\"{fqn}\");\n    \
                       return ty;\n  }}\n  \
                     static void encode(detail::pb::InboundValue& value_msg, const {q}& v) {{\n    \
                     codec<{inner}>::encode(value_msg, v.{field});\n  }}\n  \
                     static {q} decode(const detail::pb::BamlOutboundValue& v) {{\n    \
                     return {q}{{codec<{inner}>::decode(v)}};\n  }}\n}};"
                );
                continue;
            }
            EmittedShape::Carried => continue,
            EmittedShape::Opaque => {
                let fqn = c.name.wire();
                let state = GeneratorIdent::OpaqueState.token();
                let _ = writeln!(
                    buf,
                    "\ntemplate <>\nstruct codec<{q}> {{\n  \
                     static detail::pb::BamlTy baml_ty() {{\n    \
                     detail::pb::BamlTy ty;\n    \
                     ty.mutable_class_ty()->set_name(\"{fqn}\");\n    \
                     return ty;\n  }}\n  \
                     static void encode(detail::pb::InboundValue& value_msg, const {q}& v) {{\n    \
                     detail::encode_capability(value_msg, *v.{state});\n  }}\n  \
                     static {q} decode(const detail::pb::BamlOutboundValue& raw) {{\n    \
                     return {q}(detail::decode_runtime_value(raw, \"{fqn}\"));\n  }}\n  \
                     static uint64_t reference_key(const {q}& v) {{ return v.{state}->key; }}\n}};"
                );
                continue;
            }
        };

        let fqn = c.name.wire();

        buf.push_str("\ntemplate <>\n");
        let _ = writeln!(buf, "struct codec<{q}> {{");
        let _ = writeln!(
            buf,
            "  static detail::pb::BamlTy baml_ty() {{\n    \
             detail::pb::BamlTy ty;\n    \
             ty.mutable_class_ty()->set_name(\"{fqn}\");\n    \
             return ty;\n  }};"
        );
        let _ = writeln!(
            buf,
            "  static void encode(detail::pb::InboundValue& value_msg, const {q}& v) {{\n    \
             const detail::encode_level level;\n    \
             auto* cls = value_msg.mutable_class_value();"
        );
        for field in fields {
            let _ = writeln!(
                buf,
                "    {{\n      auto* entry = cls->add_fields();\n      \
                 entry->set_string_key(\"{wire}\");\n      \
                 codec<{ty}>::encode(*entry->mutable_value(), v.{name});\n    }}",
                wire = field.name.wire(),
                ty = field.ty,
                name = field.name.identifier()
            );
        }
        let _ = writeln!(
            buf,
            "    value_msg.mutable_value_type()->mutable_class_ty()->set_name(\"{fqn}\");\n  }}",
        );
        let _ = writeln!(
            buf,
            "  static {q} decode(const detail::pb::BamlOutboundValue& raw) {{\n    \
             const auto& v = detail::unwrap(raw);\n    \
             if (v.value_case() != detail::pb::BamlOutboundValue::kClassValue ||\n      \
             (!v.class_value().name().empty() &&\n       \
             v.class_value().name() != \"{fqn}\")) {{\n      \
             detail::kind_mismatch(\"class {fqn}\", v);\n    }}",
        );
        for field in fields {
            let _ = writeln!(
                buf,
                "    std::optional<{ty}> field_{name};",
                ty = field.ty,
                name = field.name.declared()
            );
        }
        buf.push_str("    for (const auto& field : v.class_value().fields()) {\n");
        let mut first = true;
        for field in fields {
            let kw = if first { "if" } else { "} else if" };
            first = false;
            let _ = writeln!(
                buf,
                "      {kw} (field.key() == \"{wire}\") {{\n        \
                 field_{name} = codec<{ty}>::decode(field.value());",
                wire = field.name.wire(),
                ty = field.ty,
                name = field.name.declared()
            );
        }
        if !fields.is_empty() {
            buf.push_str("      } else {\n");
        } else {
            buf.push_str("      {\n");
        }
        let _ = writeln!(
            buf,
            "        throw error(\"unexpected field '\" + field.key() + \"' on {fqn}\");\n      \
             }}\n    }}",
        );
        for field in fields {
            let _ = writeln!(
                buf,
                "    if (!field_{name}.has_value()) {{\n      \
                 throw error(\"missing field '{wire}' on {fqn}\");\n    }}",
                name = field.name.declared(),
                wire = field.name.wire()
            );
        }
        let ctor_args: Vec<String> = fields
            .iter()
            .map(|field| format!("std::move(*field_{})", field.name.declared()))
            .collect();
        let _ = writeln!(
            buf,
            "    return {q}{{{args}}};\n  }}\n}};",
            args = ctor_args.join(", ")
        );
    }

    buf.push_str("\n}  // namespace baml\n");
}

fn render_bindings(
    types: &[EmittedType],
    fns_by_namespace: &BTreeMap<Vec<String>, Vec<EmittedFn>>,
) -> String {
    let mut buf = String::new();
    buf.push_str(
        "// Generated by sdkgen_cpp - do not edit.\n\
         #include <baml_sdk.h>\n\n\
         #include <utility>\n\n\
         namespace baml_sdk {\n",
    );

    for t in types {
        let EmittedType::Class(c) = t else { continue };
        if c.static_methods.is_empty() && c.instance_methods.is_empty() {
            continue;
        }
        buf.push('\n');
        open_namespaces(&mut buf, &c.ns);
        for (methods, is_instance) in [(&c.static_methods, false), (&c.instance_methods, true)] {
            for f in methods {
                let (def_pos, self_type) = if is_instance {
                    (RenderPos::InstanceDef { class: c }, Some(c.self_type()))
                } else {
                    (RenderPos::StaticDef { class: c }, None)
                };
                for variant in FN_VARIANTS {
                    let _ = writeln!(buf, "\n{} {{", signature(f, def_pos, variant));
                    render_body(&mut buf, "  ", f, variant, self_type);
                    buf.push_str("}\n");
                }
            }
        }
        close_namespaces(&mut buf, &c.ns);
    }

    for (ns, fns) in fns_by_namespace {
        buf.push('\n');
        open_namespaces(&mut buf, ns);
        for f in fns {
            for variant in FN_VARIANTS {
                let _ = writeln!(buf, "\n{} {{", signature(f, RenderPos::Def, variant));
                render_body(&mut buf, "  ", f, variant, None);
                buf.push_str("}\n");
            }
        }
        close_namespaces(&mut buf, ns);
    }

    buf.push_str("\n}  // namespace baml_sdk\n");
    buf
}

const BYTECODE_CHUNK_BYTES: usize = 8192;

fn escape_bytecode(out: &mut String, bytes: &[u8]) {
    use std::fmt::Write as _;
    for &b in bytes {
        match b {
            b'"' => out.push_str("\\\""),
            b'\\' => out.push_str("\\\\"),
            b'?' => out.push_str("\\?"),
            b'\n' => out.push_str("\\n"),
            b'\r' => out.push_str("\\r"),
            b'\t' => out.push_str("\\t"),
            0x20..=0x7e => out.push(b as char),
            _ => {
                let _ = write!(out, "\\{b:03o}");
            }
        }
    }
}

fn render_inlinedbaml(
    user_baml_files: &[UserBamlFile],
    baml_bytecode: &[u8],
    embedded_baml_toml: Option<&str>,
) -> String {
    let mut buf = String::new();
    buf.push_str(
        "// Generated by sdkgen_cpp - do not edit. Embedded BAML bytecode (the\n\
         // runtime payload), the source file list (reference only), and lazy\n\
         // runtime initialization.\n\
         #include <cstddef>\n\
         #include <cstdint>\n\
         #include <mutex>\n\
         #include <string>\n\n\
         #include <baml/baml.h>\n\n\
         namespace baml_sdk {\n",
    );
    let detail = GeneratorIdent::DetailNamespace.token();
    let _ = writeln!(buf, "namespace {detail} {{");
    for rel_path in user_baml_files {
        let path = rel_path.to_string_lossy().replace('\\', "/");
        let _ = writeln!(buf, "// source: {path}");
    }
    buf.push_str("\nnamespace {\n");
    let chunks: Vec<&[u8]> = baml_bytecode.chunks(BYTECODE_CHUNK_BYTES).collect();
    for (i, chunk) in chunks.iter().enumerate() {
        let _ = writeln!(buf, "const char kBamlBytecodeChunk{i}[] =");
        for line in chunk.chunks(32) {
            buf.push_str("    \"");
            escape_bytecode(&mut buf, line);
            buf.push_str("\"\n");
        }
        buf.push_str("    ;\n");
    }
    buf.push_str(
        "struct BamlBytecodeChunk {\n  const char* data;\n  size_t len;\n};\n\
         const BamlBytecodeChunk kBamlBytecodeChunks[] = {\n",
    );
    for i in 0..chunks.len() {
        let _ = writeln!(
            buf,
            "    {{kBamlBytecodeChunk{i}, sizeof(kBamlBytecodeChunk{i}) - 1}},"
        );
    }
    let _ = writeln!(
        buf,
        "}};\nconst size_t kBamlBytecodeSize = {};\n}}  // namespace",
        baml_bytecode.len()
    );
    if let Some(embedded_baml_toml) = embedded_baml_toml {
        buf.push_str("const char kEmbeddedBamlToml[] =\n");
        for line in embedded_baml_toml.as_bytes().chunks(32) {
            buf.push_str("    \"");
            escape_bytecode(&mut buf, line);
            buf.push_str("\"\n");
        }
        buf.push_str("    ;\n");
    }
    let _ = writeln!(buf, "\nvoid {}() {{", GeneratorIdent::EnsureRuntime.token());
    let _ = writeln!(
        buf,
        "  static std::once_flag once;\n  \
         std::call_once(once, [] {{\n    \
         std::string bytecode;\n    \
         bytecode.reserve(kBamlBytecodeSize);\n    \
         for (const BamlBytecodeChunk& chunk : kBamlBytecodeChunks) {{\n      \
         bytecode.append(chunk.data, chunk.len);\n    \
         }}\n    \
         ::baml::initialize_runtime_from_blob(\n        \
         reinterpret_cast<const uint8_t*>(bytecode.data()), bytecode.size(),\n        \
         \"{version}\");\n  \
         }});\n\
         }}\n",
        version = baml_version::CANONICAL_VERSION
    );
    if embedded_baml_toml.is_some() {
        let legacy_call = format!(
            "::baml::initialize_runtime_from_blob(\n        reinterpret_cast<const uint8_t*>(bytecode.data()), bytecode.size(),\n        \"{}\");",
            baml_version::CANONICAL_VERSION
        );
        buf = buf.replace(
            &legacy_call,
            "::baml::initialize_runtime_from_blob_with_metadata(\n        reinterpret_cast<const uint8_t*>(bytecode.data()), bytecode.size(),\n        kEmbeddedBamlToml);",
        );
    }
    let _ = writeln!(buf, "}}  // namespace {detail}");
    buf.push_str("}  // namespace baml_sdk\n");
    buf
}

#[cfg(test)]
mod bytecode_escape_tests {
    use super::{BRIDGE_HEADERS, escape_bytecode, render_inlinedbaml};

    fn escaped(bytes: &[u8]) -> String {
        let mut out = String::new();
        escape_bytecode(&mut out, bytes);
        out
    }

    #[test]
    fn generated_runtime_embeds_and_validates_the_manifest() {
        let output = render_inlinedbaml(
            &[],
            b"bytecode",
            Some("[__baml_codegen]\nmetadata_version = 1\n"),
        );

        assert!(output.contains("const char kEmbeddedBamlToml[]"));
        assert!(output.contains("initialize_runtime_from_blob_with_metadata("));
        assert!(output.contains("kEmbeddedBamlToml);"));
    }

    #[test]
    fn generated_sdk_vendors_the_public_version_header() {
        for header in ["media.h", "spec.h", "version.h"] {
            assert!(
                BRIDGE_HEADERS
                    .iter()
                    .any(|(path, _)| *path == format!("include/baml/{header}")),
                "missing vendored public header {header}"
            );
        }
    }

    #[test]
    fn printable_ascii_stays_raw() {
        assert_eq!(escaped(b"abc XYZ 09"), "abc XYZ 09");
    }

    #[test]
    fn specials_escape() {
        assert_eq!(escaped(b"\"\\?"), "\\\"\\\\\\?");
        assert_eq!(escaped(b"\n\r\t"), "\\n\\r\\t");
    }

    #[test]
    fn octal_is_fixed_width_so_digits_cannot_extend_it() {
        assert_eq!(escaped(&[0x01, b'7']), "\\0017");
        assert_eq!(escaped(&[0xff, 0x00]), "\\377\\000");
    }
}

#[cfg(test)]
mod declaration_safety_tests {
    use std::collections::BTreeSet;

    use super::{Name, SymbolPool, Ty, incomplete_stored_type_issue, undeclared_alias_issue};

    fn qualified(name: &str) -> Name {
        Name::new(
            baml_base::Name::from("user"),
            vec![],
            baml_base::Name::from(name),
        )
    }

    #[test]
    fn required_and_return_types_can_name_later_classes() {
        let later = qualified("Later");
        let later_ty = Ty::Class(later, Box::new([]));
        let pool = SymbolPool::new();
        let complete = BTreeSet::new();

        assert!(
            undeclared_alias_issue(&pool, &later_ty, &complete).is_none(),
            "ordinary method declarations may use forward-declared classes"
        );
    }

    #[test]
    fn optional_arg_storage_rejects_later_classes_in_every_container() {
        let later = qualified("Later");
        let class = Ty::Class(later.clone(), Box::new([]));
        let types = [
            class.clone(),
            Ty::List(Box::new(class.clone())),
            Ty::Map {
                key: Box::new(Ty::String),
                value: Box::new(class.clone()),
            },
            Ty::Union(Box::new([class.clone(), Ty::String])),
            Ty::Union(Box::new([class, Ty::Null])),
        ];
        let pool = SymbolPool::new();
        let mut complete = BTreeSet::new();

        for ty in &types {
            assert_eq!(
                incomplete_stored_type_issue(&pool, ty, &complete),
                Some("stores incomplete class `user.Later`".to_string())
            );
        }

        complete.insert(later);
        for ty in &types {
            assert!(incomplete_stored_type_issue(&pool, ty, &complete).is_none());
        }
    }

    #[test]
    fn aliases_must_precede_in_class_method_declarations() {
        let alias = qualified("PayloadAlias");
        let alias_ty = Ty::TypeAlias(alias.clone());
        let pool = SymbolPool::new();
        let mut complete = BTreeSet::new();

        assert_eq!(
            undeclared_alias_issue(&pool, &alias_ty, &complete),
            Some("references alias `user.PayloadAlias` before its declaration".to_string())
        );

        complete.insert(alias);
        assert!(undeclared_alias_issue(&pool, &alias_ty, &complete).is_none());
    }
}

#[cfg(test)]
mod opaque_class_tests {
    use baml_base::Name as BaseName;
    use baml_sdkgen_types::{ClassProperty, FunctionArgument, Origin};

    use super::*;

    fn origin() -> Origin {
        Origin {
            source_file_path: "reflect.baml".to_string(),
            span_start: 0,
        }
    }

    fn function(name: &str, arguments: Vec<FunctionArgument>, return_type: Ty) -> Function {
        Function {
            name: BaseName::new(name),
            generic_params: vec![],
            docstring: None,
            arguments,
            return_type,
            throws: None,
            watchers: vec![],
            origin: origin(),
        }
    }

    fn generate(crossing: ClassCrossing) -> (String, String) {
        let package = Name::new(
            BaseName::new("user"),
            vec![BaseName::new("reflect")],
            BaseName::new("Package"),
        );
        let package_ty = Ty::Class(package.clone(), Box::new([]));
        let class = Class {
            name: package.clone(),
            generic_params: vec![],
            docstring: Some("An isolated runtime-compiled package.".to_string()),
            properties: vec![ClassProperty {
                name: BaseName::new("_inner"),
                docstring: Some("The runtime's own state.".to_string()),
                ty: Ty::Unknown,
                json_fallback: false,
                json_flatten: false,
                json_rename: None,
            }],
            crossing,
            static_methods: vec![],
            instance_methods: vec![function("name", vec![], Ty::String)],
            origin: origin(),
            json_omit_nulls: false,
        };
        let echo = Name::new(BaseName::new("user"), vec![], BaseName::new("echo"));
        let echo_fn = function(
            "echo",
            vec![FunctionArgument {
                name: BaseName::new("package"),
                docstring: None,
                ty: package_ty.clone(),
                default: None,
                injected: false,
            }],
            package_ty,
        );
        let mut files = to_source_code_with_bytecode(
            &SymbolPool::from([
                (package, Symbol::Class(class)),
                (echo, Symbol::Function(echo_fn)),
            ]),
            &[],
            &[],
        );
        (
            files.remove(&PathBuf::from("include/baml_sdk.h")).unwrap(),
            files.remove(&PathBuf::from("src/bindings.cc")).unwrap(),
        )
    }

    #[test]
    fn opaque_class_is_a_private_engine_handle() {
        let (header, bindings) = generate(ClassCrossing::Opaque);

        assert!(!header.contains("_inner"), "{header}");
        assert!(
            header.contains(
                " private:\n  explicit Package(std::shared_ptr<::baml::detail::capability_state> \
                 state_) : state_(std::move(state_)) {}\n  \
                 std::shared_ptr<::baml::detail::capability_state> state_;\n  \
                 friend struct ::baml::codec<Package>;\n};"
            ),
            "{header}"
        );
        assert!(
            header.contains(
                "return a.state_ && b.state_ ? a.state_->key == b.state_->key \
                 : a.state_ == b.state_;"
            ),
            "{header}"
        );
        assert!(
            header.contains("detail::encode_capability(value_msg, *v.state_);"),
            "{header}"
        );
        assert!(
            header.contains(
                "return ::baml_sdk::reflect::Package(detail::decode_runtime_value(raw, \
                 \"user.reflect.Package\"));"
            ),
            "{header}"
        );
        assert!(!header.contains("mutable_class_value"), "{header}");
        assert!(
            bindings.contains("::baml::codec<Package>::encode(w, *this);"),
            "{bindings}"
        );
        assert!(
            header.contains(
                "::baml_sdk::reflect::Package echo(const ::baml_sdk::reflect::Package& package"
            ),
            "{header}"
        );
    }

    #[test]
    fn a_carried_class_is_the_runtimes_value_type() {
        for (crossing, value_type) in [
            (ClassCrossing::Prompt, "::baml::prompt"),
            (
                ClassCrossing::Media(baml_base::ConcreteMediaKind::Image),
                "::baml::image",
            ),
        ] {
            let (header, bindings) = generate(crossing);
            assert!(
                header.contains(&format!("{value_type} echo(const {value_type}& package")),
                "{header}"
            );
            assert!(
                header.contains("struct Package {\n  Package() = delete;\n};"),
                "{header}"
            );
            assert!(
                !header.contains("codec<::baml_sdk::reflect::Package>"),
                "{header}"
            );
            assert!(!bindings.contains("codec<Package>"), "{bindings}");
            assert!(
                header.contains(
                    "user.reflect.Package.name: instance method of a class whose values are \
                     the runtime's own value type"
                ),
                "{header}"
            );
        }
    }

    #[test]
    fn host_value_class_is_the_host_value_handle() {
        let host_value = Name::new(
            BaseName::new("baml"),
            vec![BaseName::new("host")],
            BaseName::new("Value"),
        );
        let holder = Name::new(BaseName::new("user"), vec![], BaseName::new("Holder"));
        let echo = Name::new(BaseName::new("user"), vec![], BaseName::new("echo"));
        let generate = |handle: Ty, extra: Option<(Name, Symbol)>| {
            let property = |name: &str, ty: Ty| ClassProperty {
                name: BaseName::new(name),
                docstring: None,
                ty,
                json_fallback: false,
                json_flatten: false,
                json_rename: None,
            };
            let argument = |name: &str, default| FunctionArgument {
                name: BaseName::new(name),
                docstring: None,
                ty: handle.clone(),
                default,
                injected: false,
            };
            let class = Class {
                name: holder.clone(),
                generic_params: vec![],
                docstring: None,
                properties: vec![
                    property("handle", handle.clone()),
                    property("maybe", Ty::Union(Box::new([handle.clone(), Ty::Null]))),
                    property("many", Ty::List(Box::new(handle.clone()))),
                ],
                crossing: ClassCrossing::Fields,
                static_methods: vec![function(
                    "make",
                    vec![argument(
                        "seed",
                        Some(baml_sdkgen_types::FunctionArgumentDefault::Null),
                    )],
                    handle.clone(),
                )],
                instance_methods: vec![],
                origin: origin(),
                json_omit_nulls: false,
            };
            let mut pool = SymbolPool::from([
                (holder.clone(), Symbol::Class(class)),
                (
                    echo.clone(),
                    Symbol::Function(function("echo", vec![argument("value", None)], handle)),
                ),
            ]);
            pool.extend(extra);
            to_source_code_with_bytecode(&pool, &[], &[])
        };
        let host_value = generate(
            Ty::Class(host_value.clone(), Box::new([])),
            Some((
                host_value.clone(),
                Symbol::Class(Class {
                    name: host_value,
                    generic_params: vec![],
                    docstring: None,
                    properties: vec![],
                    crossing: ClassCrossing::HostValue,
                    static_methods: vec![],
                    instance_methods: vec![],
                    origin: origin(),
                    json_omit_nulls: false,
                }),
            )),
        );

        let header = PathBuf::from("include/baml_sdk.h");
        assert!(
            host_value[&header].contains("::baml::host_value handle"),
            "{}",
            host_value[&header]
        );
        assert!(
            !host_value[&header].contains("user.Holder.make:"),
            "{}",
            host_value[&header]
        );
        let skipped = "\n// Symbols not yet emitted by this sdkgen_cpp slice:\n\
                       //   baml.host.Value: crosses as the runtime's handle type, never as a \
                       struct\n";
        assert!(
            host_value[&header].contains(skipped),
            "{}",
            host_value[&header]
        );
    }

    #[test]
    fn the_crossing_selects_the_opaque_shape() {
        let (header, _) = generate(ClassCrossing::Fields);

        assert!(!header.contains("decode_runtime_value"), "{header}");
        assert!(!header.contains("capability_state"), "{header}");
        assert!(
            header.contains("user.reflect.Package: field `_inner`: type unknown"),
            "{header}"
        );
    }
}

#[cfg(test)]
mod tuple_tests {
    use baml_base::Name as BaseName;
    use baml_sdkgen_types::{FunctionArgument, Origin};

    use super::*;

    fn function(name: &str, arg: Ty, return_type: Ty) -> (Name, Symbol) {
        (
            Name::new(BaseName::new("user"), vec![], BaseName::new(name)),
            Symbol::Function(Function {
                name: BaseName::new(name),
                generic_params: vec![],
                docstring: None,
                arguments: vec![FunctionArgument {
                    name: BaseName::new("t"),
                    docstring: None,
                    ty: arg,
                    default: None,
                    injected: false,
                }],
                return_type,
                throws: None,
                watchers: vec![],
                origin: Origin {
                    source_file_path: "tuples.baml".to_string(),
                    span_start: 0,
                },
            }),
        )
    }

    fn header(pool: &SymbolPool) -> String {
        to_source_code_with_bytecode(pool, &[], &[])
            .remove(&PathBuf::from("include/baml_sdk.h"))
            .unwrap()
    }

    #[test]
    fn tuples_are_std_tuples_in_slot_order() {
        let pair = Ty::Tuple(Box::new([Ty::Int, Ty::String]));
        let swapped = Ty::Tuple(Box::new([Ty::String, Ty::Int]));
        let header = header(&SymbolPool::from([
            function("swap", pair.clone(), swapped),
            function(
                "nested",
                Ty::List(Box::new(Ty::Tuple(Box::new([pair.clone(), Ty::Bool])))),
                Ty::Union(Box::new([pair, Ty::Null])),
            ),
            function(
                "repeated",
                Ty::Tuple(Box::new([Ty::Int, Ty::Int, Ty::Int])),
                Ty::Tuple(Box::new([Ty::String])),
            ),
        ]));

        assert!(
            header.contains(
                "std::tuple<std::string, int64_t> swap(const std::tuple<int64_t, std::string>& t"
            ),
            "{header}"
        );
        assert!(
            header.contains(
                "std::optional<std::tuple<int64_t, std::string>> nested(const \
                 std::vector<std::tuple<std::tuple<int64_t, std::string>, bool>>& t"
            ),
            "{header}"
        );
        assert!(
            header.contains(
                "std::tuple<std::string> repeated(const std::tuple<int64_t, int64_t, int64_t>& t"
            ),
            "{header}"
        );
        assert!(
            !header.contains("tuple types are not yet supported"),
            "{header}"
        );
    }
}
