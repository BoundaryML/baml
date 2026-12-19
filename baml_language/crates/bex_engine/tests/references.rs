mod common;

use std::sync::Arc;

use baml_type::TypeName;
use bex_engine::{BexEngine, BexExternalValue, EngineError, FunctionCallContextBuilder};
use bex_external_types::{BexExternalAdt, TaggedHeapHandleKind, WireHead};
use common::compile_for_engine;
use indexmap::IndexMap;
use sys_native::SysOpsExt;

const SOURCE: &str = r#"
    class Marker {
        n int
    }

    function make_reader() -> baml.csv.Reader {
        baml.csv.reader("1\n2\n", options = baml.csv.ReaderOptions { has_header: false })
    }

    function lock(path: string) -> baml.fs.Lock {
        baml.fs.lock(path, 0)
    }

    function release(lock: baml.fs.Lock) -> null {
        lock.close();
        null
    }

    function next_cell(reader: baml.csv.Reader) -> string {
        if let record: baml.csv.Record = reader.next() {
            record.get_at<string>(0) ?? "missing"
        } else {
            "done"
        }
    }

    function make_token() -> baml.spawn.CancelToken {
        baml.spawn.CancelToken.new()
    }

    function cancel_token(token: baml.spawn.CancelToken) -> null {
        let _ = token.cancel();
        null
    }

    function is_cancelled(token: baml.spawn.CancelToken) -> bool {
        token.is_cancelled()
    }

    function same_token(a: baml.spawn.CancelToken, b: baml.spawn.CancelToken) -> bool {
        a == b
    }

    function open_file(path: string) -> baml.fs.File {
        baml.fs.open(path, "r")
    }

    function skip_to(file: baml.fs.File, offset: int) -> int {
        file.seek_from("start", offset)
    }

    function read_rest(file: baml.fs.File) -> string {
        file.text()
    }

    function compile_glob(pattern: string) -> baml.glob.Glob {
        baml.glob.new(pattern)
    }

    function glob_matches(glob: baml.glob.Glob, path: string) -> bool {
        glob.matches(path)
    }

    function make_span() -> trace.Span {
        trace.start_span("operation")
    }

    function finish_span(span: trace.Span) -> null {
        span.finish(1);
        null
    }

    function is_closed(span: trace.Span) -> bool {
        span.is_closed()
    }

    function make_hasher() -> baml.hash.DefaultHasher {
        baml.hash.DefaultHasher.new()
    }

    function hash_after(hasher: baml.hash.DefaultHasher, text: string) -> int {
        hasher.write(text.to_utf8());
        hasher.finish()
    }

    function hash_text(text: string) -> int {
        hash_after(baml.hash.DefaultHasher.new(), text)
    }

    function pick(hasher: bool) -> baml.hash.DefaultHasher | Marker {
        if (hasher) {
            baml.hash.DefaultHasher.new()
        } else {
            Marker { n: 1 }
        }
    }

    function make_identity() -> (x: int) -> int throws never {
        (x: int) -> int { x }
    }

    function current_package() -> reflect.Package {
        reflect.Package.current()
    }

    function same_package(package: reflect.Package) -> reflect.Package {
        package
    }

    function main() -> int { 0 }
"#;

fn engine() -> Arc<BexEngine> {
    let snapshot = compile_for_engine(SOURCE);
    Arc::new(
        BexEngine::new(snapshot, Arc::new(sys_native::SysOps::native()), Vec::new())
            .expect("Failed to create engine"),
    )
}

async fn call(
    engine: &Arc<BexEngine>,
    function: &str,
    args: Vec<BexExternalValue>,
) -> Result<BexExternalValue, EngineError> {
    engine
        .call_function(
            function,
            args,
            FunctionCallContextBuilder::new(sys_types::CallId::next()).build(),
            true,
        )
        .await
}

fn string(value: &str) -> BexExternalValue {
    BexExternalValue::String(value.into())
}

#[track_caller]
fn refusal(result: Result<BexExternalValue, EngineError>) -> String {
    match result {
        Err(EngineError::TypeMismatch { message }) => message,
        other => panic!("expected a type mismatch, got {other:?}"),
    }
}

fn default_hasher_ty<L: Clone>() -> baml_type::WireTy<L> {
    baml_type::RealizedTy::Class(
        WireHead::Static(TypeName::from_dotted_path("baml.hash.DefaultHasher")),
        Box::new([]),
    )
}

#[track_caller]
fn assert_cancel_token_reference(value: &BexExternalValue) {
    let BexExternalValue::Adt(BexExternalAdt::TaggedHeapHandle { kind, ty, .. }) = value else {
        panic!("a cancel token crosses as a live reference, got {value:?}");
    };
    assert_eq!(*kind, TaggedHeapHandleKind::RuntimeValue);
    assert_eq!(
        *ty,
        baml_type::RealizedTy::Class(
            WireHead::Static(TypeName::from_dotted_path("baml.spawn.CancelToken")),
            Box::new([]),
        )
    );
}

#[track_caller]
fn assert_issued_cancel_token(value: &BexExternalValue) {
    let BexExternalValue::Adt(BexExternalAdt::CancelToken(token)) = value else {
        panic!("a host body's cancel token is issued without a heap object, got {value:?}");
    };
    assert_eq!(
        token.ty,
        baml_type::RealizedTy::Class(
            WireHead::Static(TypeName::from_dotted_path("baml.spawn.CancelToken")),
            Box::new([]),
        )
    );
}

#[track_caller]
fn assert_hasher_reference(value: &BexExternalValue) {
    let BexExternalValue::Adt(BexExternalAdt::TaggedHeapHandle { kind, ty, .. }) = value else {
        panic!("a hasher crosses as a live reference, got {value:?}");
    };
    assert_eq!(*kind, TaggedHeapHandleKind::RuntimeValue);
    assert_eq!(*ty, default_hasher_ty());
}

#[tokio::test]
async fn a_lock_crosses_as_a_reference_to_the_held_lock() {
    let engine = engine();
    let dir = tempfile::tempdir().unwrap();
    let path = string(&dir.path().join("lock").to_string_lossy());
    let lock = call(&engine, "lock", vec![path.clone()]).await.unwrap();
    let BexExternalValue::Adt(BexExternalAdt::TaggedHeapHandle { kind, ty, .. }) = &lock else {
        panic!("a lock crosses as a live reference, got {lock:?}");
    };
    assert_eq!(*kind, TaggedHeapHandleKind::RuntimeValue);
    assert_eq!(
        *ty,
        baml_type::RealizedTy::Class(
            WireHead::Static(TypeName::from_dotted_path("baml.fs.Lock")),
            Box::new([]),
        )
    );
    assert!(call(&engine, "lock", vec![path.clone()]).await.is_err());
    call(&engine, "release", vec![lock]).await.unwrap();
    let again = call(&engine, "lock", vec![path]).await.unwrap();
    call(&engine, "release", vec![again]).await.unwrap();
}

#[tokio::test]
async fn a_class_holding_rust_type_state_crosses_by_fields_with_a_reference() {
    let engine = engine();
    let reader = call(&engine, "make_reader", vec![]).await.unwrap();
    let BexExternalValue::Instance {
        class_name, fields, ..
    } = &reader
    else {
        panic!("a csv.Reader crosses by its fields, got {reader:?}");
    };
    assert_eq!(class_name, "baml.csv.Reader");
    assert!(
        matches!(
            fields.get("_state"),
            Some(BexExternalValue::Adt(BexExternalAdt::TaggedHeapHandle {
                kind: TaggedHeapHandleKind::RuntimeValue,
                ..
            }))
        ),
        "its state is a reference: {fields:?}"
    );
    let first = call(&engine, "next_cell", vec![reader.clone()])
        .await
        .unwrap();
    let second = call(&engine, "next_cell", vec![reader]).await.unwrap();
    assert_eq!((first.clone(), second), (string("1"), string("2")));
    let fresh = call(&engine, "make_reader", vec![]).await.unwrap();
    assert_eq!(
        call(&engine, "next_cell", vec![fresh]).await.unwrap(),
        first
    );
}

#[tokio::test]
async fn a_cancel_token_crosses_as_a_reference_to_its_state() {
    let engine = engine();
    let token = call(&engine, "make_token", vec![]).await.unwrap();
    assert_cancel_token_reference(&token);
    call(&engine, "cancel_token", vec![token.clone()])
        .await
        .unwrap();
    let cancelled = call(&engine, "is_cancelled", vec![token]).await.unwrap();
    assert_eq!(cancelled, BexExternalValue::Bool(true));
    let fresh = call(&engine, "make_token", vec![]).await.unwrap();
    let fresh_cancelled = call(&engine, "is_cancelled", vec![fresh]).await.unwrap();
    assert_eq!(fresh_cancelled, BexExternalValue::Bool(false));
}

#[tokio::test]
async fn a_file_crosses_as_a_reference_to_the_open_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("crossing.txt");
    std::fs::write(&path, "Hello from BAML!").unwrap();
    let path = string(path.to_str().unwrap());

    let engine = engine();
    let file = call(&engine, "open_file", vec![path.clone()])
        .await
        .unwrap();
    let BexExternalValue::Adt(BexExternalAdt::TaggedHeapHandle { kind, ty, .. }) = &file else {
        panic!("a file crosses as a live reference, got {file:?}");
    };
    assert_eq!(*kind, TaggedHeapHandleKind::RuntimeValue);
    assert_eq!(
        *ty,
        baml_type::RealizedTy::Class(
            WireHead::Static(TypeName::from_dotted_path("baml.fs.File")),
            Box::new([]),
        )
    );
    let position = call(
        &engine,
        "skip_to",
        vec![file.clone(), BexExternalValue::Int(6)],
    )
    .await
    .unwrap();
    assert_eq!(position, BexExternalValue::Int(6));
    let rest = call(&engine, "read_rest", vec![file]).await.unwrap();
    assert_eq!(rest, string("from BAML!"));
    let fresh = call(&engine, "open_file", vec![path]).await.unwrap();
    let all = call(&engine, "read_rest", vec![fresh]).await.unwrap();
    assert_eq!(all, string("Hello from BAML!"));
}

#[tokio::test]
async fn a_glob_crosses_as_a_reference_to_its_pattern() {
    let engine = engine();
    let glob = call(&engine, "compile_glob", vec![string("*.txt")])
        .await
        .unwrap();
    let BexExternalValue::Adt(BexExternalAdt::TaggedHeapHandle { kind, ty, .. }) = &glob else {
        panic!("a glob crosses as a live reference, got {glob:?}");
    };
    assert_eq!(*kind, TaggedHeapHandleKind::RuntimeValue);
    assert_eq!(
        *ty,
        baml_type::RealizedTy::Class(
            WireHead::Static(TypeName::from_dotted_path("baml.glob.Glob")),
            Box::new([]),
        )
    );
    let text = call(
        &engine,
        "glob_matches",
        vec![glob.clone(), string("notes.txt")],
    )
    .await
    .unwrap();
    assert_eq!(text, BexExternalValue::Bool(true));
    let image = call(&engine, "glob_matches", vec![glob, string("photo.png")])
        .await
        .unwrap();
    assert_eq!(image, BexExternalValue::Bool(false));
}

#[tokio::test]
async fn a_span_crosses_as_a_reference_to_its_operation() {
    let engine = engine();
    let span = call(&engine, "make_span", vec![]).await.unwrap();
    let BexExternalValue::Adt(BexExternalAdt::TaggedHeapHandle { kind, ty, .. }) = &span else {
        panic!("a span crosses as a live reference, got {span:?}");
    };
    assert_eq!(*kind, TaggedHeapHandleKind::RuntimeValue);
    assert_eq!(
        *ty,
        baml_type::RealizedTy::Class(
            WireHead::Static(TypeName::from_dotted_path("trace.Span")),
            Box::new([]),
        )
    );
    call(&engine, "finish_span", vec![span.clone()])
        .await
        .unwrap();
    let closed = call(&engine, "is_closed", vec![span]).await.unwrap();
    assert_eq!(closed, BexExternalValue::Bool(true));
    let fresh = call(&engine, "make_span", vec![]).await.unwrap();
    let fresh_closed = call(&engine, "is_closed", vec![fresh]).await.unwrap();
    assert_eq!(fresh_closed, BexExternalValue::Bool(false));
}

#[tokio::test]
async fn a_host_body_holds_a_cancel_token_reference() {
    let engine = engine();
    let host = engine
        .begin_host_invocation(
            &bex_engine::HostDefinition {
                language: "python".into(),
                module: "application".into(),
                qualified_name: "request".into(),
                source_file: "application.py".into(),
                definition_line: 10,
                wrapper_line: 9,
                display_name: "request".into(),
            },
            None,
            &bex_vm_types::trace::TraceOptionsData::default(),
            &bex_engine::HostCallSite {
                source_file: "caller.py".into(),
                line: 20,
            },
            None,
        )
        .unwrap();
    let token = host.cancel_token().unwrap();
    assert_issued_cancel_token(&token);
    let same = call(&engine, "same_token", vec![token.clone(), token.clone()]).await;
    assert_eq!(same.unwrap(), BexExternalValue::Bool(true));
    let cancelled = call(&engine, "is_cancelled", vec![token.clone()]).await;
    assert_eq!(cancelled.unwrap(), BexExternalValue::Bool(false));
    assert!(!host.inherited_state().is_cancelled());
    call(&engine, "cancel_token", vec![token.clone()])
        .await
        .unwrap();
    let cancelled = call(&engine, "is_cancelled", vec![token]).await;
    assert_eq!(cancelled.unwrap(), BexExternalValue::Bool(true));
    assert!(host.inherited_state().is_cancelled());
    host.finish(btel_types::InvocationOutcome::Cancelled);
}

#[tokio::test]
async fn a_host_body_cancel_token_dies_with_its_runtime() {
    let issuer = engine();
    let host = issuer
        .begin_host_invocation(
            &bex_engine::HostDefinition {
                language: "python".into(),
                module: "application".into(),
                qualified_name: "request".into(),
                source_file: "application.py".into(),
                definition_line: 10,
                wrapper_line: 9,
                display_name: "request".into(),
            },
            None,
            &bex_vm_types::trace::TraceOptionsData::default(),
            &bex_engine::HostCallSite {
                source_file: "caller.py".into(),
                line: 20,
            },
            None,
        )
        .unwrap();
    let token = host.cancel_token().unwrap();
    let other = engine();
    let refused = call(&other, "is_cancelled", vec![token])
        .await
        .expect_err("another runtime refuses the token");
    assert!(
        refused
            .to_string()
            .contains("belongs to a different BAML runtime"),
        "{refused}"
    );
    host.finish(btel_types::InvocationOutcome::Ok);
}

#[tokio::test]
async fn a_rust_type_instance_crosses_as_a_reference() {
    let engine = engine();
    let hasher = call(&engine, "make_hasher", vec![]).await.unwrap();
    assert_hasher_reference(&hasher);
}

#[tokio::test]
async fn a_rust_type_instance_comes_back_as_the_same_instance() {
    let engine = engine();
    let hasher = call(&engine, "make_hasher", vec![]).await.unwrap();
    call(&engine, "hash_after", vec![hasher.clone(), string("a")])
        .await
        .unwrap();
    let after_both = call(&engine, "hash_after", vec![hasher, string("b")])
        .await
        .unwrap();
    let fresh = call(&engine, "hash_text", vec![string("ab")])
        .await
        .unwrap();
    assert_eq!(after_both, fresh);
    let only_b = call(&engine, "hash_text", vec![string("b")]).await.unwrap();
    assert_ne!(after_both, only_b);
}

#[tokio::test]
async fn a_host_never_builds_a_rust_type_instance() {
    let engine = engine();
    let forged = BexExternalValue::Instance {
        class_name: "baml.hash.DefaultHasher".to_string(),
        type_args: Vec::new(),
        fields: IndexMap::new(),
    };
    let message = refusal(call(&engine, "hash_after", vec![forged, string("a")]).await);
    assert!(
        message.contains("`baml.hash.DefaultHasher` is the runtime's own"),
        "{message}"
    );
}

#[tokio::test]
async fn a_reference_of_another_type_does_not_fill_a_rust_type_slot() {
    let engine = engine();
    let closure = call(&engine, "make_identity", vec![]).await.unwrap();
    let message = refusal(call(&engine, "hash_after", vec![closure, string("a")]).await);
    assert!(
        message.contains("does not match the declared type `baml.hash.DefaultHasher`"),
        "{message}"
    );
}

#[tokio::test]
async fn a_rust_type_instance_selects_its_union_arm() {
    let engine = engine();
    let picked = call(&engine, "pick", vec![BexExternalValue::Bool(true)])
        .await
        .unwrap();
    let BexExternalValue::Union { value, metadata } = &picked else {
        panic!("a union return carries its selected arm, got {picked:?}");
    };
    assert_eq!(metadata.selected_option, default_hasher_ty());
    assert_hasher_reference(value);
}

#[tokio::test]
async fn a_capability_crosses_as_an_opaque_reference_and_comes_back() {
    let engine = engine();
    let package = call(&engine, "current_package", vec![]).await.unwrap();
    let BexExternalValue::Adt(BexExternalAdt::TaggedHeapHandle {
        kind: TaggedHeapHandleKind::RuntimeValue,
        ty,
        heap_handle,
    }) = &package
    else {
        panic!("a reflect.Package crosses as an opaque reference, got {package:?}");
    };
    assert_eq!(ty.to_string(), "reflect.Package");
    let returned = call(&engine, "same_package", vec![package.clone()])
        .await
        .unwrap();
    let BexExternalValue::Adt(BexExternalAdt::TaggedHeapHandle {
        heap_handle: returned,
        ..
    }) = &returned
    else {
        panic!("the package comes back as a reference, got {returned:?}");
    };
    assert_eq!(
        returned, heap_handle,
        "the instance that comes back is the one that went in"
    );
}

#[tokio::test]
async fn a_host_never_builds_a_capability() {
    let engine = engine();
    let forged = BexExternalValue::instance(
        "reflect.Package",
        IndexMap::from_iter([("_inner", BexExternalValue::Null)]),
    );
    let error = call(&engine, "same_package", vec![forged])
        .await
        .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("is the runtime's own; pass the instance you received"),
        "a by-fields reflect.Package is refused: {error}"
    );
}

#[tokio::test]
async fn a_reference_from_another_runtime_is_refused() {
    let origin = engine();
    let package = call(&origin, "current_package", vec![]).await.unwrap();
    let other = engine();
    let error = call(&other, "same_package", vec![package])
        .await
        .unwrap_err();
    assert!(
        error.to_string().contains("different BAML runtime"),
        "a reference into another runtime is refused: {error}"
    );
}
