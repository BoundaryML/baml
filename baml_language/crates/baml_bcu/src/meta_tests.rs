//! Round-trip and digest tests for [`BcuMeta`].

use std::collections::BTreeSet;

use baml_base::{ClaimedIdentity, LangPackage, Name};
use baml_type::{
    BuiltinKind, FunctionParamMode, FunctionParamTy, Interface, ParamTy, Ty, WireName,
    wire::{DepSlot, Locator},
};
use indexmap::IndexMap;

use crate::{
    BcuMeta, COMPILER_VERSION, ExportedAssociatedType, ExportedClassBody, ExportedFieldAttrs,
    ExportedFunction, ExportedImpl, ExportedImplOrigin, ExportedType, ExportedValue,
    ExternalCallTarget, ExternalLinkability, FunctionThrowSets, PackageInterface, QuoteFile,
    ReExport,
};

fn sample_meta() -> BcuMeta {
    let own_user = WireName::own(Vec::new(), Name::new("User"));
    let own_color = WireName::own(vec![Name::new("ui")], Name::new("Color"));
    let own_show = WireName::own(Vec::new(), Name::new("Show"));
    let own_id = WireName::own(Vec::new(), Name::new("UserId"));
    let http_client = WireName::qualified(
        DepSlot::of_dependency_index(0),
        Vec::new(),
        Name::new("Client"),
    );
    let net_socket = WireName::qualified(
        DepSlot::of_dependency_index(2),
        vec![Name::new("tcp")],
        Name::new("Socket"),
    );
    let baml_image = WireName::qualified(
        DepSlot::of_dependency_index(1),
        vec![Name::new("media")],
        Name::new("Image"),
    );

    let t_param = ParamTy::new(0, Name::new("T"));
    let self_param = ParamTy::new(0, Name::new("Self"));
    let show_iface = Interface::new(own_show.clone(), Box::new([]), Box::new([]));

    let mut types: IndexMap<Vec<Name>, IndexMap<Name, ExportedType<WireName>>> =
        IndexMap::new();
    let root_types = types.entry(Vec::new()).or_default();
    root_types.insert(
        Name::new("Show"),
        ExportedType::Interface {
            qtn: own_show.clone(),
            docstring: None,
            self_param,
            generic_params: Vec::new(),
            param_bounds: Vec::new(),
            requires: Vec::new(),
            associated_types: vec![ExportedAssociatedType {
                name: Name::new("Output"),
                bound: None,
                default: Some(Ty::String),
            }],
            fields: Vec::new(),
            required_methods: vec![ExportedFunction {
                name: Name::new("show"),
                docstring: None,
                params: vec![FunctionParamTy {
                    name: Some(Name::new("self")),
                    ty: Ty::TypeVar(ParamTy::new(0, Name::new("Self"))),
                    mode: FunctionParamMode::Required,
                }],
                return_type: Ty::String,
                callable_throws: Ty::Never,
                generic_params: Vec::new(),
                generic_param_bounds: Vec::new(),
                builtin_kind: None,
                target: ExternalCallTarget::Interface {
                    interface: own_show.clone(),
                    method: Name::new("show"),
                },
                linkability: ExternalLinkability::Linkable,
                is_language_internal: false,
                is_tagged_template_tag: false,
                origin: crate::mir::FunctionOrigin::UserDefined,
                inline: None,
            }],
            default_methods: Vec::new(),
            in_class_only: false,
            default_impl: None,
        },
    );
    root_types.insert(
        Name::new("User"),
        ExportedType::Class {
            qtn: own_user.clone(),
            docstring: None,
            body: ExportedClassBody::Fields(vec![
                (Name::new("name"), Ty::String, ExportedFieldAttrs::default()),
                (
                    Name::new("avatar"),
                    Ty::Class(baml_image, Box::new([])),
                    ExportedFieldAttrs::default(),
                ),
                (
                    Name::new("client"),
                    Ty::Class(http_client.clone(), Box::new([])),
                    ExportedFieldAttrs::default(),
                ),
                (
                    Name::new("socket"),
                    Ty::Class(net_socket, Box::new([])),
                    ExportedFieldAttrs::default(),
                ),
            ]),
            methods: vec![ExportedFunction {
                name: Name::new("id"),
                docstring: None,
                params: vec![FunctionParamTy {
                    name: Some(Name::new("self")),
                    ty: Ty::Class(own_user.clone(), Box::new([Ty::TypeVar(t_param.clone())])),
                    mode: FunctionParamMode::Required,
                }],
                return_type: Ty::TypeVar(t_param.clone()),
                callable_throws: Ty::Never,
                generic_params: Vec::new(),
                generic_param_bounds: Vec::new(),
                builtin_kind: None,
                target: ExternalCallTarget::Method {
                    class: own_user,
                    name: Name::new("id"),
                },
                linkability: ExternalLinkability::Linkable,
                is_language_internal: false,
                is_tagged_template_tag: false,
                origin: crate::mir::FunctionOrigin::UserDefined,
                inline: None,
            }],
            generic_params: vec![t_param],
            generic_param_bounds: vec![vec![show_iface.clone()]],
            is_panic: false,
            crossing: baml_type::ClassCrossing::Fields,
            json_omit_nulls: false,
        },
    );
    root_types.insert(
        Name::new("UserId"),
        ExportedType::TypeAlias {
            qtn: own_id,
            generic_params: Vec::new(),
            generic_param_bounds: Vec::new(),
            resolved: Ty::Int,
        },
    );
    types.entry(vec![Name::new("ui")]).or_default().insert(
        Name::new("Color"),
        ExportedType::Enum {
            qtn: own_color,
            docstring: None,
            variants: vec![Name::new("Red"), Name::new("Blue")],
            variant_attrs: vec![
                crate::ExportedEnumVariantAttrs::default(),
                crate::ExportedEnumVariantAttrs::default(),
            ],
        },
    );

    let mut values: IndexMap<Vec<Name>, IndexMap<Name, ExportedValue<WireName>>> =
        IndexMap::new();
    values.entry(Vec::new()).or_default().insert(
        Name::new("DEFAULT_PORT"),
        ExportedValue {
            name: Name::new("DEFAULT_PORT"),
            ty: Ty::Int,
        },
    );

    let mut functions: IndexMap<Vec<Name>, IndexMap<Name, ExportedFunction<WireName>>> =
        IndexMap::new();
    let parse_fn = WireName::own(Vec::new(), Name::new("parse"));
    functions.entry(Vec::new()).or_default().insert(
        Name::new("parse"),
        ExportedFunction {
            name: Name::new("parse"),
            docstring: None,
            params: vec![
                FunctionParamTy {
                    name: Some(Name::new("raw")),
                    ty: Ty::String,
                    mode: FunctionParamMode::Required,
                },
                FunctionParamTy {
                    name: Some(Name::new("strict")),
                    ty: Ty::Bool,
                    mode: FunctionParamMode::Optional,
                },
            ],
            return_type: Ty::Int,
            callable_throws: Ty::String,
            generic_params: Vec::new(),
            generic_param_bounds: Vec::new(),
            builtin_kind: Some(BuiltinKind::Vm),
            target: ExternalCallTarget::Free { function: parse_fn },
            linkability: ExternalLinkability::ReservedBuiltin,
            is_language_internal: false,
            is_tagged_template_tag: false,
            origin: crate::mir::FunctionOrigin::UserDefined,
            inline: None,
        },
    );

    let mut reexports: IndexMap<Vec<Name>, IndexMap<Name, ReExport<WireName>>> =
        IndexMap::new();
    reexports
        .entry(Vec::new())
        .or_default()
        .insert(Name::new("HttpClient"), ReExport::Type(http_client));

    let impls = vec![ExportedImpl {
        interface: show_iface,
        for_ty_pattern: Ty::Int,
        generic_params: Vec::new(),
        param_bounds: Vec::new(),
        associated_types: vec![(Name::new("Output"), Ty::String)],
        field_links: Vec::new(),
        origin: ExportedImplOrigin::OutOfBody,
        methods: vec![ExportedFunction {
            name: Name::new("show"),
            docstring: None,
            params: vec![FunctionParamTy {
                name: Some(Name::new("self")),
                ty: Ty::Int,
                mode: FunctionParamMode::Required,
            }],
            return_type: Ty::String,
            callable_throws: Ty::Never,
            generic_params: Vec::new(),
            generic_param_bounds: Vec::new(),
            builtin_kind: None,
            target: ExternalCallTarget::Interface {
                interface: own_show,
                method: Name::new("show"),
            },
            linkability: ExternalLinkability::Linkable,
            is_language_internal: false,
            is_tagged_template_tag: false,
            origin: crate::mir::FunctionOrigin::UserDefined,
            inline: None,
        }],
    }];

    BcuMeta {
        claimed: ClaimedIdentity {
            registry: None,
            organization: Some("acme".to_owned()),
            name: Some("app".to_owned()),
        },
        compiler_version: COMPILER_VERSION.to_owned(),
        dependencies: {
            let mut table = baml_type::wire::Dependencies::default();
            let http = table.add_direct(Name::new("http"), [0xab; 32]);
            table.add_language(LangPackage::Baml);
            table.add_via(http, Name::new("net"), [0xef; 32]);
            table
        },
        rows: PackageInterface {
            types,
            functions,
            values,
            throw_sets: FunctionThrowSets::default(),
            namespaces: BTreeSet::from([Vec::new(), vec![Name::new("ui")]]),
            impls,
            reexports,
        },
        inline_mir: crate::InlineMirSection::default(),
        quote_files: Vec::new(),
    }
}

#[test]
fn borsh_and_artifact_round_trip() {
    // Only an interface in deterministic form decodes.
    let meta = sample_meta().in_deterministic_form();

    let raw = borsh::to_vec(&meta).expect("BcuMeta serializes with borsh");
    let from_raw = borsh::from_slice::<BcuMeta>(&raw).expect("BcuMeta deserializes from borsh");
    assert_eq!(meta, from_raw);

    let artifact = meta
        .encode_artifact()
        .expect("BcuMeta encodes into artifact");
    let from_artifact =
        BcuMeta::decode_artifact(&artifact).expect("BcuMeta decodes from artifact");
    assert_eq!(meta, from_artifact);

    let artifact_digest =
        baml_artifact::payload_digest(baml_artifact::ArtifactKind::PackageInterface, &artifact)
            .expect("artifact payload digest computes");
    assert_eq!(meta.payload_digest(), artifact_digest);
}

#[test]
fn payload_digest_is_deterministic_and_sensitive_to_changes() {
    let meta = sample_meta();
    let digest_a = meta.payload_digest();
    let digest_b = meta.payload_digest();
    assert_eq!(digest_a, digest_b);

    let mut modified = meta.clone();
    modified.claimed.name = Some("renamed".to_owned());
    assert_ne!(digest_a, modified.payload_digest());

    let mut modified_rows = meta.clone();
    modified_rows.rows.values.clear();
    assert_ne!(digest_a, modified_rows.payload_digest());

    // Changing a transitive dependency's digest must change the payload digest.
    let mut modified_transitive = meta;
    if let Locator::Package { digest, .. } = &mut modified_transitive.dependencies.entries[2] {
        *digest = [0x99; 32];
    } else {
        panic!("expected transitive locator at index 2");
    }
    assert_ne!(digest_a, modified_transitive.payload_digest());
}
