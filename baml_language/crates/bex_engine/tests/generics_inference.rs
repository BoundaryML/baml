mod common;

use std::sync::Arc;

use bex_engine::{BexEngine, BexExternalValue as BEV, EngineError, FunctionCallContextBuilder};
use bex_external_types::{WireHead, WireTy};
use bex_resource_types::{HostValueArc, HostValueKind};
use common::compile_for_engine;
use indexmap::{IndexMap, indexmap};
use sys_native::SysOpsExt;

async fn call_infer(source: &str, function: &str, args: Vec<BEV>) -> Result<BEV, EngineError> {
    call_with_bindings(source, function, args, IndexMap::new()).await
}

async fn call_with_bindings(
    source: &str,
    function: &str,
    args: Vec<BEV>,
    type_args: IndexMap<&str, WireTy>,
) -> Result<BEV, EngineError> {
    let snapshot = compile_for_engine(source);
    let engine = Arc::new(
        BexEngine::new(snapshot, Arc::new(sys_native::SysOps::native()), Vec::new())
            .expect("Failed to create engine"),
    );
    let type_args = type_args
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect();
    engine
        .call_function(
            function,
            args,
            FunctionCallContextBuilder::new(sys_types::CallId::next())
                .with_type_args(type_args)
                .build(),
            true,
        )
        .await
}

fn s(v: &str) -> BEV {
    BEV::String(v.into())
}

fn int_callable(arc: Arc<HostValueArc>) -> BEV {
    BEV::HostCallable {
        handle: arc,
        params: Box::new([baml_type::RealizedFunctionParamTy::required(
            None,
            bex_engine::WireTy::Int,
        )]),
        ret: Box::new(WireTy::int()),
        throws: Box::new(WireTy::unknown()),
    }
}

const IDENTITY: &str = r#"
    function identity<T>(x: T) -> string { reflect.Type.of<T>().to_string() }
    function main() -> int { 0 }
"#;

#[tokio::test]
async fn infer_identity_int() {
    let out = call_infer(IDENTITY, "identity", vec![BEV::Int(5)])
        .await
        .unwrap();
    assert_eq!(out, BEV::String("int".into()));
}

#[tokio::test]
async fn infer_identity_string_widens() {
    let out = call_infer(IDENTITY, "identity", vec![s("hi")])
        .await
        .unwrap();
    assert_eq!(out, BEV::String("string".into()));
}

#[tokio::test]
async fn infer_identity_bool() {
    let out = call_infer(IDENTITY, "identity", vec![BEV::Bool(true)])
        .await
        .unwrap();
    assert_eq!(out, BEV::String("bool".into()));
}

#[tokio::test]
async fn infer_identity_null_binds_null() {
    let out = call_infer(IDENTITY, "identity", vec![BEV::Null])
        .await
        .unwrap();
    assert_eq!(out, BEV::String("null".into()));
}

#[tokio::test]
async fn infer_identity_generic_instance() {
    let source = r#"
        class GenericBox<T> { value T }
        function identity<T>(x: T) -> string { reflect.Type.of<T>().to_string() }
        function main() -> int { 0 }
    "#;
    let arg = BEV::instance_generic(
        "GenericBox",
        vec![WireTy::int()],
        indexmap::IndexMap::from_iter([("value", BEV::Int(5))]),
    );
    let out = call_infer(source, "identity", vec![arg]).await.unwrap();
    let BEV::String(rendered) = &out else {
        panic!("expected string, got {out:?}");
    };
    assert!(
        rendered.as_str().contains("GenericBox") && rendered.as_str().contains("int"),
        "unexpected render: {rendered:?}"
    );
}

#[tokio::test]
async fn infer_make_triple_structural() {
    let source = r#"
        function make_triple<A, B, C>(a: A, b: B[], c: map<string, C>) -> string {
            reflect.Type.of<A | B | C>().to_string()
        }
        function main() -> int { 0 }
    "#;
    let b = BEV::Array {
        element_type: WireTy::string(),
        items: vec![s("a"), s("b")],
    };
    let c = BEV::Map {
        key_type: WireTy::string(),
        value_type: WireTy::Bool,
        entries: indexmap::IndexMap::from_iter([("k".to_string(), BEV::Bool(true))]),
    };
    let out = call_infer(source, "make_triple", vec![BEV::Int(1), b, c])
        .await
        .unwrap();
    let BEV::String(rendered) = &out else {
        panic!("expected string, got {out:?}");
    };
    let r = rendered.as_str();
    assert!(
        r.contains("int") && r.contains("string") && r.contains("bool"),
        "expected A=int, B=string, C=bool in render, got {r:?}"
    );
}

#[tokio::test]
async fn infer_second_of_nested_generic() {
    let source = r#"
        class GenericPair<A, B> { first A second B }
        function second_of<T>(p: GenericPair<int, T>) -> string { reflect.Type.of<T>().to_string() }
        function main() -> int { 0 }
    "#;
    let arg = BEV::instance_generic(
        "GenericPair",
        vec![WireTy::int(), WireTy::string()],
        indexmap::IndexMap::from_iter([("first", BEV::Int(1)), ("second", s("hi"))]),
    );
    let out = call_infer(source, "second_of", vec![arg]).await.unwrap();
    assert_eq!(out, BEV::String("string".into()));
}

const CHOOSE: &str = r#"
    function choose<T>(left: T, right: T) -> string { reflect.Type.of<T>().to_string() }
    function main() -> int { 0 }
"#;

#[tokio::test]
async fn infer_choose_same_type_merges_to_one() {
    let out = call_infer(CHOOSE, "choose", vec![BEV::Int(5), BEV::Int(6)])
        .await
        .unwrap();
    assert_eq!(out, BEV::String("int".into()));
}

#[tokio::test]
async fn infer_choose_divergent_unions() {
    let out = call_infer(CHOOSE, "choose", vec![BEV::Int(5), s("a")])
        .await
        .unwrap();
    let BEV::String(rendered) = &out else {
        panic!("expected string, got {out:?}");
    };
    assert!(
        rendered.as_str().contains("int") && rendered.as_str().contains("string"),
        "expected an int|string union render, got {rendered:?}"
    );
}

#[tokio::test]
async fn partial_explicit_seed_then_infer() {
    let source = r#"
        function make_triple<A, B, C>(a: A, b: B[], c: map<string, C>) -> string {
            reflect.Type.of<A | B | C>().to_string()
        }
        function main() -> int { 0 }
    "#;
    let b = BEV::Array {
        element_type: WireTy::string(),
        items: vec![s("x")],
    };
    let c = BEV::Map {
        key_type: WireTy::string(),
        value_type: WireTy::Bool,
        entries: indexmap::IndexMap::from_iter([("k".to_string(), BEV::Bool(true))]),
    };
    let out = call_with_bindings(
        source,
        "make_triple",
        vec![BEV::Int(1), b, c],
        indexmap! {
            "A" => WireTy::Union(
                Box::new([WireTy::int(), WireTy::Float]),
            )
        },
    )
    .await
    .unwrap();
    let BEV::String(rendered) = &out else {
        panic!("expected string, got {out:?}");
    };
    let r = rendered.as_str();
    assert!(
        r.contains("float") && r.contains("string") && r.contains("bool"),
        "explicit A=int|float should be honored (render carries float); got {r:?}"
    );
}

#[tokio::test]
async fn explicit_binding_widens_inferred_type() {
    let out = call_with_bindings(
        IDENTITY,
        "identity",
        vec![BEV::Int(5)],
        indexmap! {
            "T" => WireTy::Union(
                Box::new([WireTy::int(), WireTy::string()]),
            )
        },
    )
    .await
    .unwrap();
    let BEV::String(rendered) = &out else {
        panic!("expected string, got {out:?}");
    };
    assert!(
        rendered.as_str().contains("int") && rendered.as_str().contains("string"),
        "explicit T=int|string should render the wider union, got {rendered:?}"
    );
}

#[tokio::test]
async fn a_bounded_type_parameter_takes_one_concrete_implementor() {
    let source = r#"
        interface Named {
            function label(self) -> string throws never;
        }
        implement Named for int {
            function label(self) -> string throws never { "int" }
        }
        implement Named for string {
            function label(self) -> string throws never { "string" }
        }
        class Plain { x: int }
        function same<T extends Named>(a: T, b: T) -> bool { a.label() == b.label() }
        function main() -> int { 0 }
    "#;
    assert_eq!(
        call_infer(source, "same", vec![BEV::Int(1), BEV::Int(1)])
            .await
            .unwrap(),
        BEV::Bool(true)
    );
    let err = call_infer(source, "same", vec![BEV::Int(1), s("x")])
        .await
        .expect_err("a union is not a concrete implementor");
    let EngineError::TypeMismatch { message } = &err else {
        panic!("expected TypeMismatch, got {err:?}");
    };
    assert!(
        message.contains("same")
            && message.contains("`T`")
            && message.contains("one concrete type")
            && message.contains("Named"),
        "{message}"
    );
    let plain = || BEV::Instance {
        class_name: "user.Plain".to_string(),
        type_args: vec![],
        fields: IndexMap::from([("x".to_string(), BEV::Int(1))]),
    };
    let err = call_with_bindings(
        source,
        "same",
        vec![plain(), plain()],
        indexmap! { "T" => WireTy::Class(
        WireHead::Static(baml_type::TypeName::from_dotted_path("user.Plain")), Box::new([])) },
    )
    .await
    .expect_err("`Plain` does not implement `Named`");
    let EngineError::TypeMismatch { message } = &err else {
        panic!("expected TypeMismatch, got {err:?}");
    };
    assert!(
        message.contains("must implement")
            && message.contains("Plain")
            && message.contains("does not"),
        "{message}"
    );
    let err = call_with_bindings(
        source,
        "same",
        vec![s("x"), s("x")],
        indexmap! { "T" => WireTy::Literal(
            baml_type::Literal::String("x".into()),
            baml_type::Freshness::Regular,
        ) },
    )
    .await
    .expect_err("a literal type is not a concrete implementor");
    let EngineError::TypeMismatch { message } = &err else {
        panic!("expected TypeMismatch, got {err:?}");
    };
    assert!(
        message.contains("one concrete type") && message.contains("\"x\""),
        "{message}"
    );
}

#[tokio::test]
async fn a_static_methods_bounds_are_checked_under_an_unbound_class_parameter() {
    let source = r#"
        interface Named<X> {
            function label(self, other: X) -> string throws never;
        }
        implement Named<int> for int {
            function label(self, other: int) -> string throws never { "int" }
        }
        class Box<T> {
            value T
            function both<U extends Named<U>>(a: U, b: U) -> string { a.label(b) + b.label(a) }
        }
        class Tagged<T extends Named<T>> {
            value T
            function zero() -> int { 0 }
        }
        function main() -> int { 0 }
    "#;
    assert_eq!(
        call_infer(source, "Box.both", vec![BEV::Int(1), BEV::Int(2)])
            .await
            .unwrap(),
        s("intint")
    );
    let err = call_infer(source, "Box.both", vec![BEV::Bool(true), BEV::Bool(false)])
        .await
        .expect_err("`bool` does not implement `Named<bool>`");
    let EngineError::TypeMismatch { message } = &err else {
        panic!("expected TypeMismatch, got {err:?}");
    };
    assert!(
        message.contains("`both`")
            && message.contains("`U`")
            && message.contains("must implement")
            && message.contains("Named<bool>"),
        "{message}"
    );
    let err = call_infer(source, "Tagged.zero", vec![])
        .await
        .expect_err("an unbound bounded parameter is a refusal");
    let EngineError::TypeMismatch { message } = &err else {
        panic!("expected TypeMismatch, got {err:?}");
    };
    assert!(
        message.contains("`zero`") && message.contains("`T`") && message.contains("bind"),
        "{message}"
    );
    assert_eq!(
        call_with_bindings(
            source,
            "Tagged.zero",
            vec![],
            indexmap! { "T" => WireTy::int() }
        )
        .await
        .unwrap(),
        BEV::Int(0)
    );
}

#[tokio::test]
async fn a_generic_interface_parameter_takes_an_explicit_type_argument() {
    let source = r#"
        interface Container<T> {
            function get(self) -> T throws never;
        }
        class IntBox {
            item: int
            implements Container<int> {
                function get(self) -> int throws never { self.item }
            }
        }
        function unwrap<T>(c: Container<T>) -> T { c.get() }
        function main() -> int { 0 }
    "#;
    let boxed = BEV::Instance {
        class_name: "user.IntBox".to_string(),
        type_args: vec![],
        fields: IndexMap::from([("item".to_string(), BEV::Int(7))]),
    };
    assert_eq!(
        call_with_bindings(
            source,
            "unwrap",
            vec![boxed.clone()],
            indexmap! { "T" => WireTy::Int }
        )
        .await
        .unwrap(),
        BEV::Int(7)
    );
    let err = call_infer(source, "unwrap", vec![boxed])
        .await
        .expect_err("inference through an implementation is not supported yet");
    let EngineError::TypeMismatch { message } = &err else {
        panic!("expected TypeMismatch, got {err:?}");
    };
    assert!(message.contains("could not infer a type"), "{message}");
}

#[tokio::test]
async fn body_only_var_still_requires_binding() {
    let source = r#"
        function one_type_arg<T>() -> string { reflect.Type.of<T>().to_string() }
        function main() -> int { 0 }
    "#;
    let err = call_infer(source, "one_type_arg", vec![])
        .await
        .expect_err("body-only T cannot be inferred");
    let EngineError::TypeMismatch { message } = &err else {
        panic!("expected TypeMismatch, got {err:?}");
    };
    assert!(
        message.contains("one_type_arg")
            && message.contains('T')
            && message.contains("one_type_arg<int>"),
        "unfriendly must-specify message: {message:?}"
    );
    assert!(
        !message.contains("<:")
            && !message.to_lowercase().contains("covariant")
            && !message.contains("_types"),
        "message leaks jargon or internal `_types=` syntax: {message:?}"
    );
}

#[tokio::test]
async fn return_only_var_still_requires_binding() {
    let source = r#"
        function parse_as<T>(source: string) -> T throws string { throw source }
        function main() -> int { 0 }
    "#;
    let err = call_infer(source, "parse_as", vec![s("42")])
        .await
        .expect_err("return-only T cannot be inferred");
    assert!(
        matches!(err, EngineError::TypeMismatch { .. }),
        "got {err:?}"
    );
}

fn host_only() -> BEV {
    BEV::HostValue(HostValueArc::new(
        bex_resource_types::HostKey::new(1).expect("nonzero"),
        HostValueKind::Opaque,
    ))
}

#[tokio::test]
async fn infer_identity_host_only_binds_host_value() {
    let out = call_infer(IDENTITY, "identity", vec![host_only()])
        .await
        .unwrap();
    let BEV::String(rendered) = &out else {
        panic!("expected string, got {out:?}");
    };
    assert_eq!(rendered.as_str(), "baml.host.Value");
}

#[tokio::test]
async fn infer_choose_known_and_host_only() {
    let out = call_infer(CHOOSE, "choose", vec![BEV::Int(5), host_only()])
        .await
        .unwrap();
    let BEV::String(rendered) = &out else {
        panic!("expected string, got {out:?}");
    };
    assert_eq!(rendered.as_str(), "int | baml.host.Value");
}

#[tokio::test]
async fn f2_wrap_host_only_returns_generic_box_of_host_value() {
    let source = r#"
        class GenericBox<T> { value T }
        function wrap<T>(x: T) -> GenericBox<T> { GenericBox<T> { value: x } }
        function main() -> int { 0 }
    "#;
    let out = call_infer(source, "wrap", vec![host_only()]).await.unwrap();
    assert!(
        matches!(&out, BEV::Instance { class_name, .. } if class_name.contains("GenericBox")),
        "expected a GenericBox instance, got {out:?}"
    );
}

#[tokio::test]
async fn nested_generic_instances_state_their_arguments_at_every_level() {
    let source = r#"
        class GenericBox<T> { value T }
        function identity<T>(x: T) -> string { reflect.Type.of<T>().to_string() }
        function main() -> int { 0 }
    "#;
    let inner_ty = WireTy::Class(
        WireHead::Static(baml_type::TypeName::from_dotted_path("GenericBox")),
        Box::new([WireTy::string()]),
    );
    let inner = BEV::instance_generic(
        "GenericBox",
        vec![WireTy::string()],
        indexmap::IndexMap::from_iter([("value", s("hello"))]),
    );
    let outer = BEV::instance_generic(
        "GenericBox",
        vec![inner_ty],
        indexmap::IndexMap::from_iter([("value", inner)]),
    );
    let out = call_infer(source, "identity", vec![outer]).await.unwrap();
    let BEV::String(r) = &out else {
        panic!("expected string, got {out:?}");
    };
    assert_eq!(r.as_str(), "GenericBox<GenericBox<string>>");
}

#[tokio::test]
async fn j13_closure_typed_param_poisons_typevars_must_specify() {
    let source = r#"
        function apply<T, R>(f: (T) -> R, x: T) -> string {
            reflect.Type.of<T>().to_string()
        }
        function main() -> int { 0 }
    "#;
    let f = int_callable(HostValueArc::new(
        bex_resource_types::HostKey::new(1).expect("nonzero"),
        HostValueKind::Callable,
    ));
    let err = call_infer(source, "apply", vec![f, BEV::Int(5)])
        .await
        .expect_err("T and R are closure-poisoned ⇒ must be specified explicitly");
    assert!(
        matches!(err, EngineError::TypeMismatch { .. }),
        "expected a must-specify TypeMismatch, got {err:?}"
    );
}

#[tokio::test]
async fn j13_closure_poisoned_typevars_succeed_when_specified() {
    let source = r#"
        function apply<T, R>(f: (T) -> R, x: T) -> string {
            reflect.Type.of<T>().to_string()
        }
        function main() -> int { 0 }
    "#;
    let f = int_callable(HostValueArc::new(
        bex_resource_types::HostKey::new(2).expect("nonzero"),
        HostValueKind::Callable,
    ));
    let out = call_with_bindings(
        source,
        "apply",
        vec![f, BEV::Int(5)],
        indexmap! {
            "T" => WireTy::int(),
            "R" => WireTy::int(),
        },
    )
    .await
    .unwrap();
    assert_eq!(out, BEV::String("int".into()));
}

#[tokio::test]
async fn infer_identity_empty_array_binds_its_stated_element_type() {
    let arg = BEV::Array {
        element_type: WireTy::int(),
        items: vec![],
    };
    let out = call_infer(IDENTITY, "identity", vec![arg]).await.unwrap();
    assert_eq!(out, BEV::String("int[]".into()));
}

#[tokio::test]
async fn infer_identity_empty_map_binds_its_stated_value_type() {
    let arg = BEV::Map {
        key_type: WireTy::string(),
        value_type: WireTy::int(),
        entries: indexmap::IndexMap::new(),
    };
    let out = call_infer(IDENTITY, "identity", vec![arg]).await.unwrap();
    assert_eq!(out, BEV::String("map<string, int>".into()));
}

const MAYBE_ID: &str = r#"
    function maybe_id<T>(x: T?) -> string { reflect.Type.of<T>().to_string() }
    function main() -> int { 0 }
"#;

#[tokio::test]
async fn infer_maybe_id_present_value() {
    let out = call_infer(MAYBE_ID, "maybe_id", vec![BEV::Int(5)])
        .await
        .unwrap();
    assert_eq!(out, BEV::String("int".into()));
}

#[tokio::test]
async fn infer_maybe_id_null_binds_never() {
    let out = call_infer(MAYBE_ID, "maybe_id", vec![BEV::Null])
        .await
        .unwrap();
    assert_eq!(out, BEV::String("never".into()));
}

const TAG_OR_VALUE_REFLECT: &str = r#"
    function tag_or_value<T>(x: T | string | null) -> string {
        reflect.Type.of<T>().to_string()
    }
    function main() -> int { 0 }
"#;

#[tokio::test]
async fn infer_tag_or_value_binds_t_from_int() {
    let out = call_infer(TAG_OR_VALUE_REFLECT, "tag_or_value", vec![BEV::Int(5)])
        .await
        .unwrap();
    assert_eq!(out, BEV::String("int".into()));
}

#[tokio::test]
async fn infer_tag_or_value_string_arg_binds_never() {
    let out = call_infer(TAG_OR_VALUE_REFLECT, "tag_or_value", vec![s("hi")])
        .await
        .unwrap();
    assert_eq!(out, BEV::String("never".into()));
}

#[tokio::test]
async fn infer_tag_or_value_null_binds_never() {
    let out = call_infer(TAG_OR_VALUE_REFLECT, "tag_or_value", vec![BEV::Null])
        .await
        .unwrap();
    assert_eq!(out, BEV::String("never".into()));
}

const TAG_OR_VALUE_MATCH: &str = r#"
    function tag_or_value<T>(x: T | string | null) -> T? {
        match (x) {
            let s: string => null,
            null => null,
            let v: T => v,
        }
    }
    function main() -> int { 0 }
"#;

#[tokio::test]
async fn infer_tag_or_value_match_roundtrips_int() {
    let out = call_infer(TAG_OR_VALUE_MATCH, "tag_or_value", vec![BEV::Int(5)])
        .await
        .unwrap();
    assert_eq!(out, BEV::Int(5));
}

#[tokio::test]
async fn infer_identity_media_binds_concrete_media_type() {
    use bex_external_types::{BexExternalAdt, ConcreteMediaKind};
    let media = bex_vm_types::MediaValue::from_url(
        ConcreteMediaKind::Image,
        "http://example.com/y.png",
        Some("image/png"),
    );
    let arg = BEV::Adt(BexExternalAdt::Media(media));
    let out = call_infer(IDENTITY, "identity", vec![arg]).await.unwrap();
    assert_eq!(out, BEV::String("image".into()));
}

#[tokio::test]
#[ignore = "Declares `map<K, int[]>` (a type-variable map key), now forbidden — map keys must be `string` (a typevar could bind to a non-string). Un-ignore only if bounded string-keyed generic maps are supported."]
async fn infer_nonempty_map_binds_key_despite_valueless_values() {
    let src = r#"
        function map_key<K>(m: map<K, int[]>) -> string { reflect.Type.of<K>().to_string() }
        function main() -> int { 0 }
    "#;
    let mut entries = indexmap::IndexMap::new();
    entries.insert(
        "a".to_string(),
        BEV::Array {
            element_type: WireTy::int(),
            items: vec![],
        },
    );
    let arg = BEV::Map {
        key_type: WireTy::string(),
        value_type: WireTy::List(Box::new(WireTy::int())),
        entries,
    };
    let out = call_infer(src, "map_key", vec![arg]).await.unwrap();
    assert_eq!(out, BEV::String("string".into()));
}

#[tokio::test]
async fn gatea_class_method_body_only_var_should_reject() {
    let src = r#"
        class Helper {
            function reflect_t<T>() -> string { reflect.Type.of<T>().to_string() }
        }
        function main() -> int { 0 }
    "#;
    let out = call_infer(src, "Helper.reflect_t", vec![]).await;
    assert!(
        matches!(out, Err(EngineError::TypeMismatch { .. })),
        "expected Gate A rejection of body-only T, got {out:?}"
    );
}

#[tokio::test]
async fn unbound_generic_instance_is_refused() {
    let source = r#"
        class GenericBox<T> { value T }
        function identity<T>(x: T) -> string { reflect.Type.of<T>().to_string() }
        function main() -> int { 0 }
    "#;
    let arg = BEV::instance(
        "GenericBox",
        indexmap::IndexMap::from_iter([("value", BEV::Int(5))]),
    );
    let err = call_infer(source, "identity", vec![arg]).await.unwrap_err();
    let EngineError::TypeMismatch { message } = &err else {
        panic!("expected a type mismatch, got {err:?}");
    };
    assert!(
        message.contains("takes 1 type argument(s), 0 were stated"),
        "{message}"
    );
}

#[tokio::test]
async fn unbound_instance_under_a_generic_class_formal_is_refused() {
    let source = r#"
        class GenericPair<A, B> { first A second B }
        function second_of<T>(p: GenericPair<int, T>) -> string { reflect.Type.of<T>().to_string() }
        function main() -> int { 0 }
    "#;
    let unbound = BEV::instance(
        "GenericPair",
        indexmap::IndexMap::from_iter([("first", BEV::Int(1)), ("second", s("hi"))]),
    );
    let err = call_infer(source, "second_of", vec![unbound])
        .await
        .unwrap_err();
    assert!(
        matches!(&err, EngineError::TypeMismatch { message } if message.contains("type argument")),
        "{err:?}"
    );
}

fn arr(element_type: WireTy, items: Vec<BEV>) -> BEV {
    BEV::Array {
        element_type,
        items,
    }
}

fn int_map(value_type: WireTy, entries: &[(&str, BEV)]) -> BEV {
    BEV::Map {
        key_type: WireTy::string(),
        value_type,
        entries: entries
            .iter()
            .map(|(k, v)| (k.to_string(), v.clone()))
            .collect(),
    }
}

const PAIR: &str = r#"
    function pair<T>(a: T[], b: T[]) -> string { reflect.Type.of<T>().to_string() }
    function main() -> int { 0 }
"#;

#[tokio::test]
async fn infer_pair_invariant_list_conflict_rejects() {
    let a = arr(WireTy::int(), vec![BEV::Int(1)]);
    let b = arr(WireTy::string(), vec![s("x")]);
    let err = call_infer(PAIR, "pair", vec![a, b])
        .await
        .expect_err("invariant list conflict must reject");
    let EngineError::TypeMismatch { message } = &err else {
        panic!("expected TypeMismatch, got {err:?}");
    };
    assert!(
        message.contains("pair")
            && message.contains("int")
            && message.contains("string")
            && message.contains("same type in every argument"),
        "unfriendly conflict message: {message:?}"
    );
    assert!(
        !message.contains("<:")
            && !message.to_lowercase().contains("invariant")
            && !message.to_lowercase().contains("meet"),
        "message leaks type-theory jargon: {message:?}"
    );
}

#[tokio::test]
async fn infer_pair_invariant_list_agree_binds() {
    let a = arr(WireTy::int(), vec![BEV::Int(1)]);
    let b = arr(WireTy::int(), vec![BEV::Int(2)]);
    let out = call_infer(PAIR, "pair", vec![a, b]).await.unwrap();
    assert_eq!(out, BEV::String("int".into()));
}

#[tokio::test]
async fn infer_choose_union_outside_container_joins() {
    let a = arr(WireTy::int(), vec![BEV::Int(1)]);
    let b = arr(WireTy::string(), vec![s("x")]);
    let out = call_infer(CHOOSE, "choose", vec![a, b]).await.unwrap();
    let BEV::String(rendered) = &out else {
        panic!("expected string, got {out:?}");
    };
    let r = rendered.as_str();
    assert!(
        r.contains("int") && r.contains("string") && r.contains("[]"),
        "expected `int[] | string[]` render, got {r:?}"
    );
}

#[tokio::test]
async fn infer_merge_invariant_map_value_conflict_rejects() {
    let src = r#"
        function merge<T>(a: map<string, T>, b: map<string, T>) -> string {
            reflect.Type.of<T>().to_string()
        }
        function main() -> int { 0 }
    "#;
    let a = int_map(WireTy::int(), &[("k", BEV::Int(1))]);
    let b = int_map(WireTy::string(), &[("k", s("x"))]);
    let err = call_infer(src, "merge", vec![a, b])
        .await
        .expect_err("invariant map-value conflict must reject");
    assert!(
        matches!(err, EngineError::TypeMismatch { .. }),
        "got {err:?}"
    );
}

#[tokio::test]
async fn infer_combine_invariant_class_arg_conflict_rejects() {
    let src = r#"
        class GenericBox<T> { value T }
        function combine<T>(x: GenericBox<T>, y: GenericBox<T>) -> string {
            reflect.Type.of<T>().to_string()
        }
        function main() -> int { 0 }
    "#;
    let x = BEV::instance_generic(
        "GenericBox",
        vec![WireTy::int()],
        indexmap::IndexMap::from_iter([("value", BEV::Int(1))]),
    );
    let y = BEV::instance_generic(
        "GenericBox",
        vec![WireTy::string()],
        indexmap::IndexMap::from_iter([("value", s("x"))]),
    );
    let err = call_infer(src, "combine", vec![x, y])
        .await
        .expect_err("invariant class-arg conflict must reject");
    assert!(
        matches!(err, EngineError::TypeMismatch { .. }),
        "got {err:?}"
    );
}

#[tokio::test]
async fn infer_glue_invariant_vs_covariant_conflict_rejects() {
    let src = r#"
        function glue<T>(bare: T, arr: T[]) -> string { reflect.Type.of<T>().to_string() }
        function main() -> int { 0 }
    "#;
    let arr_arg = arr(WireTy::string(), vec![s("x")]);
    let err = call_infer(src, "glue", vec![BEV::Int(1), arr_arg])
        .await
        .expect_err("invariant×covariant conflict must reject");
    assert!(
        matches!(err, EngineError::TypeMismatch { .. }),
        "got {err:?}"
    );
}

#[tokio::test]
async fn infer_glue_invariant_and_covariant_agree_binds() {
    let src = r#"
        function glue<T>(bare: T, arr: T[]) -> string { reflect.Type.of<T>().to_string() }
        function main() -> int { 0 }
    "#;
    let arr_arg = arr(WireTy::int(), vec![BEV::Int(2)]);
    let out = call_infer(src, "glue", vec![BEV::Int(1), arr_arg])
        .await
        .unwrap();
    assert_eq!(out, BEV::String("int".into()));
}

#[tokio::test]
async fn infer_triple_choose_three_covariant_join() {
    let src = r#"
        function triple_choose<T>(a: T, b: T, c: T) -> string {
            reflect.Type.of<T>().to_string()
        }
        function main() -> int { 0 }
    "#;
    let out = call_infer(
        src,
        "triple_choose",
        vec![BEV::Int(5), s("asdf"), BEV::Bool(true)],
    )
    .await
    .unwrap();
    let BEV::String(rendered) = &out else {
        panic!("expected string, got {out:?}");
    };
    let r = rendered.as_str();
    assert!(
        r.contains("int") && r.contains("string") && r.contains("bool"),
        "expected int|string|bool, got {r:?}"
    );
}

#[tokio::test]
async fn infer_make_triple_heterogeneous_list_element_unions() {
    let src = r#"
        function make_triple<A, B, C>(a: A, b: B[], c: map<string, C>) -> string {
            reflect.Type.of<A | B | C>().to_string()
        }
        function main() -> int { 0 }
    "#;
    let b = arr(
        WireTy::Union(Box::from_iter([WireTy::int(), WireTy::string()])),
        vec![BEV::Int(1), s("x")],
    );
    let c = int_map(WireTy::Bool, &[("k", BEV::Bool(true))]);
    let out = call_infer(src, "make_triple", vec![BEV::Int(1), b, c])
        .await
        .unwrap();
    let BEV::String(rendered) = &out else {
        panic!("expected string, got {out:?}");
    };
    let r = rendered.as_str();
    assert!(
        r.contains("int") && r.contains("string") && r.contains("bool"),
        "expected B=int|string in the A|B|C render, got {r:?}"
    );
}

#[tokio::test]
async fn infer_two_typevar_union_is_uninferrable_rejects() {
    let src = r#"
        function two_in_union<T, U>(x: T | U | int) -> string {
            reflect.Type.of<T | U>().to_string()
        }
        function main() -> int { 0 }
    "#;
    let err = call_infer(src, "two_in_union", vec![s("hello")])
        .await
        .expect_err("two free vars in one union are un-inferrable");
    assert!(
        matches!(err, EngineError::TypeMismatch { .. }),
        "got {err:?}"
    );
}

#[tokio::test]
async fn infer_identity_known_class_instance() {
    let src = r#"
        class StringIntPair { my_string string my_int int }
        function identity<T>(x: T) -> string { reflect.Type.of<T>().to_string() }
        function main() -> int { 0 }
    "#;
    let arg = BEV::instance(
        "StringIntPair",
        indexmap::IndexMap::from_iter([("my_string", s("a")), ("my_int", BEV::Int(1))]),
    );
    let out = call_infer(src, "identity", vec![arg]).await.unwrap();
    let BEV::String(rendered) = &out else {
        panic!("expected string, got {out:?}");
    };
    assert!(
        rendered.as_str().contains("StringIntPair"),
        "expected T = StringIntPair, got {rendered:?}"
    );
}

fn pair_rt(first: WireTy, second: WireTy) -> WireTy {
    WireTy::Class(
        WireHead::Static(baml_type::TypeName::local(baml_type::Name::new(
            "GenericPair",
        ))),
        Box::new([first, second]),
    )
}

#[tokio::test]
async fn infer_extract_four_vars_from_nested_generic() {
    let src = r#"
        class GenericPair<A, B> { first A second B }
        function extract<A, B, C, D>(a: GenericPair<GenericPair<A, B>, GenericPair<C, D>>) -> string {
            reflect.Type.of<A | B | C | D>().to_string()
        }
        function main() -> int { 0 }
    "#;
    let inner1 = BEV::instance_generic(
        "GenericPair",
        vec![WireTy::int(), WireTy::string()],
        indexmap::IndexMap::from_iter([("first", BEV::Int(1)), ("second", s("a"))]),
    );
    let inner2 = BEV::instance_generic(
        "GenericPair",
        vec![WireTy::Bool, WireTy::Float],
        indexmap::IndexMap::from_iter([("first", BEV::Bool(true)), ("second", BEV::Float(1.5))]),
    );
    let arg = BEV::instance_generic(
        "GenericPair",
        vec![
            pair_rt(WireTy::int(), WireTy::string()),
            pair_rt(WireTy::Bool, WireTy::Float),
        ],
        indexmap::IndexMap::from_iter([("first", inner1), ("second", inner2)]),
    );
    let out = call_infer(src, "extract", vec![arg]).await.unwrap();
    let BEV::String(rendered) = &out else {
        panic!("expected string, got {out:?}");
    };
    let r = rendered.as_str();
    assert!(
        r.contains("int") && r.contains("string") && r.contains("bool") && r.contains("float"),
        "expected all four vars, got {r:?}"
    );
}

#[tokio::test]
async fn explicit_binding_contradicted_by_scalar_actual_rejects() {
    let src = r#"
        function make_triple<A, B, C>(a: A, b: B[], c: map<string, C>) -> string {
            reflect.Type.of<A | B | C>().to_string()
        }
        function main() -> int { 0 }
    "#;
    let b = BEV::Array {
        element_type: WireTy::string(),
        items: vec![s("x")],
    };
    let c = BEV::Map {
        key_type: WireTy::string(),
        value_type: WireTy::Bool,
        entries: indexmap::IndexMap::from_iter([("k".to_string(), BEV::Bool(true))]),
    };
    let err = call_with_bindings(
        src,
        "make_triple",
        vec![s("nope"), b, c],
        indexmap! { "A" => WireTy::int() },
    )
    .await
    .expect_err("a string actual must not satisfy the explicit `A=int` binding");
    let EngineError::TypeMismatch { message } = &err else {
        panic!("expected TypeMismatch, got {err:?}");
    };
    assert!(
        message.contains("make_triple") && message.contains("int") && message.contains("string"),
        "unfriendly C4 message: {message:?}"
    );
    assert!(
        !message.contains("<:") && !message.to_lowercase().contains("variance"),
        "message leaks type-theory jargon: {message:?}"
    );
}

#[tokio::test]
async fn infer_choose_divergent_generic_instances_union() {
    let src = r#"
        class GenericBox<T> { value T }
        function choose<T>(left: T, right: T) -> string { reflect.Type.of<T>().to_string() }
        function main() -> int { 0 }
    "#;
    let x = BEV::instance_generic(
        "GenericBox",
        vec![WireTy::int()],
        indexmap::IndexMap::from_iter([("value", BEV::Int(1))]),
    );
    let y = BEV::instance_generic(
        "GenericBox",
        vec![WireTy::string()],
        indexmap::IndexMap::from_iter([("value", s("x"))]),
    );
    let out = call_infer(src, "choose", vec![x, y]).await.unwrap();
    let BEV::String(rendered) = &out else {
        panic!("expected string, got {out:?}");
    };
    let r = rendered.as_str();
    assert!(
        r.contains("GenericBox") && r.contains("int") && r.contains("string"),
        "expected GenericBox<int> | GenericBox<string>, got {r:?}"
    );
}

#[tokio::test]
async fn infer_tag_or_value_binds_generic_instance() {
    let src = r#"
        class GenericBox<T> { value T }
        function tag_or_value<T>(x: T | string | null) -> string {
            reflect.Type.of<T>().to_string()
        }
        function main() -> int { 0 }
    "#;
    let arg = BEV::instance_generic(
        "GenericBox",
        vec![WireTy::string()],
        indexmap::IndexMap::from_iter([("value", s("asdf"))]),
    );
    let out = call_infer(src, "tag_or_value", vec![arg]).await.unwrap();
    let BEV::String(rendered) = &out else {
        panic!("expected string, got {out:?}");
    };
    let r = rendered.as_str();
    assert!(
        r.contains("GenericBox") && r.contains("string"),
        "expected T = GenericBox<string>, got {r:?}"
    );
}

#[tokio::test]
async fn infer_identity_enum_binds_enum_type() {
    let src = r#"
        enum SomeEnum { VARIANT OTHER }
        function identity<T>(x: T) -> string { reflect.Type.of<T>().to_string() }
        function main() -> int { 0 }
    "#;
    let arg = BEV::Variant {
        enum_name: "SomeEnum".to_string(),
        variant_name: "VARIANT".to_string(),
    };
    let out = call_infer(src, "identity", vec![arg]).await.unwrap();
    let BEV::String(rendered) = &out else {
        panic!("expected string, got {out:?}");
    };
    assert!(
        rendered.as_str().contains("SomeEnum"),
        "expected T = SomeEnum, got {rendered:?}"
    );
}

fn box_rt(inner: WireTy) -> WireTy {
    WireTy::Class(
        WireHead::Static(baml_type::TypeName::local(baml_type::Name::new(
            "GenericBox",
        ))),
        Box::new([inner]),
    )
}

#[tokio::test]
async fn a3_nested_fully_bound_generic_instance() {
    let source = r#"
        class GenericBox<T> { value T }
        function identity<T>(x: T) -> string { reflect.Type.of<T>().to_string() }
        function main() -> int { 0 }
    "#;
    let inner = BEV::instance_generic(
        "GenericBox",
        vec![WireTy::string()],
        indexmap::IndexMap::from_iter([("value", s("hello"))]),
    );
    let outer = BEV::instance_generic(
        "GenericBox",
        vec![box_rt(WireTy::string())],
        indexmap::IndexMap::from_iter([("value", inner)]),
    );
    let out = call_infer(source, "identity", vec![outer]).await.unwrap();
    let BEV::String(rendered) = &out else {
        panic!("expected string, got {out:?}");
    };
    let r = rendered.as_str();
    assert!(
        r.matches("GenericBox").count() >= 2 && r.contains("string"),
        "expected nested GenericBox<GenericBox<string>>, got {r:?}"
    );
}

const READ_T: &str = r#"
    class ContainerShapes<T> {
      item T
      items T[]
      by_key map<string, T>
      maybe T?
      mixed T | string | null
    }
    function read_t<T>(shape: ContainerShapes<T>) -> string {
        reflect.Type.of<T>().to_string()
    }
    function main() -> int { 0 }
"#;

#[tokio::test]
async fn b3_read_items_from_instance_wire_arg() {
    let shape = BEV::instance_generic(
        "ContainerShapes",
        vec![WireTy::int()],
        indexmap::IndexMap::from_iter([
            ("item", BEV::Int(1)),
            (
                "items",
                arr(WireTy::int(), vec![BEV::Int(1), BEV::Int(2), BEV::Int(3)]),
            ),
            ("by_key", int_map(WireTy::int(), &[("k", BEV::Int(4))])),
            ("maybe", BEV::Null),
            ("mixed", BEV::Null),
        ]),
    );
    let out = call_infer(READ_T, "read_t", vec![shape]).await.unwrap();
    assert_eq!(out, BEV::String("int".into()));
}

#[tokio::test]
async fn b6_read_items_empty_fields_bound_instance_keeps_wire_arg() {
    let shape = BEV::instance_generic(
        "ContainerShapes",
        vec![WireTy::int()],
        indexmap::IndexMap::from_iter([
            ("item", BEV::Int(1)),
            ("items", arr(WireTy::int(), vec![])),
            ("by_key", int_map(WireTy::int(), &[])),
            ("maybe", BEV::Null),
            ("mixed", BEV::Null),
        ]),
    );
    let out = call_infer(READ_T, "read_t", vec![shape]).await.unwrap();
    assert_eq!(out, BEV::String("int".into()));
}

#[tokio::test]
async fn b4_list_head_recursive_generic_wire_arg() {
    let src = r#"
        class GenericRecursive<T> { value T next GenericRecursive<T>? }
        function list_head_t<T>(list: GenericRecursive<T>) -> string {
            reflect.Type.of<T>().to_string()
        }
        function main() -> int { 0 }
    "#;
    let tail = BEV::instance_generic(
        "GenericRecursive",
        vec![WireTy::int()],
        indexmap::IndexMap::from_iter([("value", BEV::Int(8)), ("next", BEV::Null)]),
    );
    let head = BEV::instance_generic(
        "GenericRecursive",
        vec![WireTy::int()],
        indexmap::IndexMap::from_iter([("value", BEV::Int(7)), ("next", tail)]),
    );
    let out = call_infer(src, "list_head_t", vec![head]).await.unwrap();
    assert_eq!(out, BEV::String("int".into()));
}

#[tokio::test]
async fn b7_first_or_empty_list_free_fn_binds_stated_element_type() {
    let src = r#"
        function first_or<T>(xs: T[]) -> string { reflect.Type.of<T>().to_string() }
        function main() -> int { 0 }
    "#;
    let out = call_infer(src, "first_or", vec![arr(WireTy::int(), vec![])])
        .await
        .unwrap();
    assert_eq!(out, BEV::String("int".into()));
}

#[tokio::test]
async fn b9_values_of_empty_map_free_fn_binds_stated_value_type() {
    let src = r#"
        function values_of<T>(m: map<string, T>) -> string {
            reflect.Type.of<T>().to_string()
        }
        function main() -> int { 0 }
    "#;
    let out = call_infer(src, "values_of", vec![int_map(WireTy::int(), &[])])
        .await
        .unwrap();
    assert_eq!(out, BEV::String("int".into()));
}

const GENERIC_BOX_METHODS: &str = r#"
    class GenericBox<T> {
      value T
      function get(self) -> string { reflect.Type.of<T>().to_string() }
      function pair_with<U>(self, other: U) -> string {
          reflect.Type.of<T | U>().to_string()
      }
      function new<V>(value: V) -> GenericBox<V> { GenericBox<V> { value: value } }
    }
    function main() -> int { 0 }
"#;

#[tokio::test]
async fn l1_method_class_var_from_receiver() {
    let recv = BEV::instance_generic(
        "GenericBox",
        vec![WireTy::int()],
        indexmap::IndexMap::from_iter([("value", BEV::Int(5))]),
    );
    let out = call_infer(GENERIC_BOX_METHODS, "GenericBox.get", vec![recv])
        .await
        .unwrap();
    assert_eq!(out, BEV::String("int".into()));
}

#[tokio::test]
async fn l2_method_class_and_method_vars() {
    let recv = BEV::instance_generic(
        "GenericBox",
        vec![WireTy::int()],
        indexmap::IndexMap::from_iter([("value", BEV::Int(5))]),
    );
    let out = call_infer(
        GENERIC_BOX_METHODS,
        "GenericBox.pair_with",
        vec![recv, s("hi")],
    )
    .await
    .unwrap();
    let BEV::String(r) = &out else {
        panic!("expected string, got {out:?}");
    };
    assert!(
        r.as_str().contains("int") && r.as_str().contains("string"),
        "expected `int | string`, got {r:?}"
    );
}

#[tokio::test]
async fn l3_static_method_infers_own_var() {
    let out = call_infer(GENERIC_BOX_METHODS, "GenericBox.new", vec![BEV::Int(5)])
        .await
        .unwrap();
    let BEV::Instance {
        class_name, fields, ..
    } = &out
    else {
        panic!("expected a GenericBox instance, got {out:?}");
    };
    assert!(class_name.contains("GenericBox"), "got {class_name:?}");
    assert_eq!(fields.get("value"), Some(&BEV::Int(5)));
}

#[tokio::test]
async fn l4_named_static_distinct_method_vars() {
    let src = r#"
        class NamedStatic<A, B, C> {
          first A
          second B
          third C
          function make<D, E>(d: D, e: E) -> string {
              reflect.Type.of<D | E>().to_string()
          }
        }
        function main() -> int { 0 }
    "#;
    let out = call_infer(src, "NamedStatic.make", vec![BEV::Int(1), s("x")])
        .await
        .unwrap();
    let BEV::String(r) = &out else {
        panic!("expected string, got {out:?}");
    };
    assert!(
        r.as_str().contains("int") && r.as_str().contains("string"),
        "expected `int | string`, got {r:?}"
    );
}

#[tokio::test]
async fn l5_unbound_receiver_is_refused() {
    let recv = BEV::instance(
        "GenericBox",
        indexmap::IndexMap::from_iter([("value", BEV::Int(5))]),
    );
    let err = call_infer(
        GENERIC_BOX_METHODS,
        "GenericBox.pair_with",
        vec![recv, s("x")],
    )
    .await
    .unwrap_err();
    assert!(
        matches!(&err, EngineError::TypeMismatch { message } if message.contains("type argument")),
        "{err:?}"
    );
}

#[tokio::test]
async fn het_array_element_type_is_the_stated_union() {
    let src = r#"
        function elem_type<T>(xs: T[]) -> string { reflect.Type.of<T>().to_string() }
        function main() -> int { 0 }
    "#;
    let xs = arr(
        WireTy::Union(Box::from_iter([WireTy::int(), WireTy::string()])),
        vec![BEV::Int(1), s("x")],
    );
    let out = call_infer(src, "elem_type", vec![xs]).await.unwrap();
    let BEV::String(r) = &out else {
        panic!("expected string, got {out:?}");
    };
    assert!(
        r.as_str().contains("int") && r.as_str().contains("string"),
        "expected unified `int | string`, got {r:?}"
    );
}

#[tokio::test]
async fn container_shapes_binds_t_from_stated_arguments() {
    let shape = BEV::instance_generic(
        "ContainerShapes",
        vec![WireTy::int()],
        indexmap::IndexMap::from_iter([
            ("item", BEV::Int(1)),
            (
                "items",
                arr(WireTy::int(), vec![BEV::Int(1), BEV::Int(2), BEV::Int(3)]),
            ),
            ("by_key", int_map(WireTy::int(), &[("k", BEV::Int(4))])),
            ("maybe", BEV::Null),
            ("mixed", BEV::Null),
        ]),
    );
    let out = call_infer(READ_T, "read_t", vec![shape]).await.unwrap();
    assert_eq!(out, BEV::String("int".into()));
}

#[tokio::test]
async fn nested_generic_pair_binds_every_var_from_stated_arguments() {
    let src = r#"
        class GenericPair<A, B> { first A second B }
        function extract<A, B, C, D>(a: GenericPair<GenericPair<A, B>, GenericPair<C, D>>) -> string {
            reflect.Type.of<A | B | C | D>().to_string()
        }
        function main() -> int { 0 }
    "#;
    let pair = |first: WireTy, second: WireTy| {
        WireTy::Class(
            WireHead::Static(baml_type::TypeName::from_dotted_path("GenericPair")),
            Box::new([first, second]),
        )
    };
    let inner1 = BEV::instance_generic(
        "GenericPair",
        vec![WireTy::int(), WireTy::string()],
        indexmap::IndexMap::from_iter([("first", BEV::Int(1)), ("second", s("a"))]),
    );
    let inner2 = BEV::instance_generic(
        "GenericPair",
        vec![WireTy::Bool, WireTy::Float],
        indexmap::IndexMap::from_iter([("first", BEV::Bool(true)), ("second", BEV::Float(1.5))]),
    );
    let arg = BEV::instance_generic(
        "GenericPair",
        vec![
            pair(WireTy::int(), WireTy::string()),
            pair(WireTy::Bool, WireTy::Float),
        ],
        indexmap::IndexMap::from_iter([("first", inner1), ("second", inner2)]),
    );
    let out = call_infer(src, "extract", vec![arg]).await.unwrap();
    let BEV::String(r) = &out else {
        panic!("expected string, got {out:?}");
    };
    assert_eq!(r.as_str(), "int | string | bool | float");
}

#[tokio::test]
async fn nested_instance_whose_argument_contradicts_its_inner_is_refused() {
    let src = r#"
        class GenericPair<A, B> { first A second B }
        function extract<A, B>(a: GenericPair<A, B>) -> string {
            reflect.Type.of<A | B>().to_string()
        }
        function main() -> int { 0 }
    "#;
    let inner = BEV::instance_generic(
        "GenericPair",
        vec![WireTy::Bool, WireTy::Float],
        indexmap::IndexMap::from_iter([("first", BEV::Bool(true)), ("second", BEV::Float(1.5))]),
    );
    let arg = BEV::instance_generic(
        "GenericPair",
        vec![WireTy::int(), WireTy::string()],
        indexmap::IndexMap::from_iter([("first", inner), ("second", s("a"))]),
    );
    let err = call_infer(src, "extract", vec![arg]).await.unwrap_err();
    assert!(
        matches!(&err, EngineError::TypeMismatch { message } if message.contains(".first")),
        "{err:?}"
    );
}

#[tokio::test]
async fn triple_choose_join_includes_enum_and_concrete_class() {
    let src = r#"
        enum SomeEnum { VARIANT OTHER }
        class StringIntPair { my_string string my_int int }
        function triple_choose<T>(a: T, b: T, c: T) -> string {
            reflect.Type.of<T>().to_string()
        }
        function main() -> int { 0 }
    "#;
    let enum_val = BEV::Variant {
        enum_name: "SomeEnum".to_string(),
        variant_name: "VARIANT".to_string(),
    };
    let class_val = BEV::instance(
        "StringIntPair",
        indexmap::IndexMap::from_iter([("my_string", s("a")), ("my_int", BEV::Int(1))]),
    );
    let out = call_infer(src, "triple_choose", vec![BEV::Int(5), enum_val, class_val])
        .await
        .unwrap();
    let BEV::String(r) = &out else {
        panic!("expected string, got {out:?}");
    };
    let r = r.as_str();
    assert!(
        r.contains("int") && r.contains("SomeEnum") && r.contains("StringIntPair"),
        "expected `int | SomeEnum | StringIntPair`, got {r:?}"
    );
}

const BOX_OR_INT: &str = r#"
    class Box<T> { value T }
    function f<T>(x: Box<T> | int) -> string { reflect.Type.of<T>().to_string() }
    function g<T>(x: T[] | string) -> string { reflect.Type.of<T>().to_string() }
    function h<T, U>(x: T | U) -> string { reflect.Type.of<T>().to_string() }
    function main() -> int { 0 }
"#;

fn boxed_string() -> BEV {
    BEV::Instance {
        class_name: "user.Box".to_string(),
        type_args: vec![WireTy::String],
        fields: IndexMap::from([("value".to_string(), s("x"))]),
    }
}

#[tokio::test]
async fn infer_union_member_binds_the_variable_it_carries() {
    assert_eq!(
        call_infer(BOX_OR_INT, "f", vec![boxed_string()])
            .await
            .unwrap(),
        s("string")
    );
    let ints = BEV::Array {
        element_type: WireTy::Int,
        items: vec![BEV::Int(1)],
    };
    assert_eq!(
        call_infer(BOX_OR_INT, "g", vec![ints]).await.unwrap(),
        s("int")
    );
}

#[tokio::test]
async fn infer_union_member_a_fixed_sibling_takes_leaves_the_variable_never() {
    assert_eq!(
        call_infer(BOX_OR_INT, "f", vec![BEV::Int(1)])
            .await
            .unwrap(),
        s("never")
    );
}

#[tokio::test]
async fn infer_two_direct_variables_under_one_union_is_a_must_specify_refusal() {
    let err = call_infer(BOX_OR_INT, "h", vec![BEV::Int(1)])
        .await
        .expect_err("`T | U` cannot be inferred from one value");
    let EngineError::TypeMismatch { message } = &err else {
        panic!("expected TypeMismatch, got {err:?}");
    };
    assert!(
        message.contains("`h`") && message.contains('T') && !message.contains("never"),
        "{message}"
    );
}
