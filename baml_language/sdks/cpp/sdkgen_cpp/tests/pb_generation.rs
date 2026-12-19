use std::{collections::BTreeMap, fs, path::PathBuf, process::Command};

const PROTO_FILES: &[&str] = &[
    "baml_bridge/cffi/v1/baml_handle.proto",
    "baml_bridge/cffi/v1/baml_inbound.proto",
    "baml_bridge/cffi/v1/baml_outbound.proto",
    "baml_bridge/cffi/v1/baml_type.proto",
];

fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../..")
}

fn pb_root() -> PathBuf {
    workspace_root().join("sdks/cpp/bridge_cpp/pb")
}

fn generate() -> BTreeMap<String, String> {
    let types_root = workspace_root().join("crates/bridge_ctypes/types");
    let out = tempfile::tempdir().expect("temp dir");
    let protoc = protoc_bin_vendored::protoc_bin_path().expect("vendored protoc");
    let status = Command::new(protoc)
        .arg(format!("--proto_path={}", types_root.display()))
        .arg(format!("--cpp_out={}", out.path().display()))
        .args(PROTO_FILES.iter().map(|p| types_root.join(p)))
        .status()
        .expect("run protoc");
    assert!(status.success(), "protoc failed");

    let mut files = BTreeMap::new();
    for proto in PROTO_FILES {
        for ext in ["pb.h", "pb.cc"] {
            let rel = proto.replace(".proto", &format!(".{ext}"));
            let content = fs::read_to_string(out.path().join(&rel))
                .unwrap_or_else(|e| panic!("protoc did not produce {rel}: {e}"))
                .replace("\r\n", "\n");
            let content = content
                .lines()
                .map(str::trim_end)
                .collect::<Vec<_>>()
                .join("\n")
                + "\n";
            files.insert(rel, content);
        }
    }
    files
}

#[test]
fn checked_in_pb_sources_match_proto() {
    for (rel, expected) in generate() {
        let path = pb_root().join(&rel);
        let actual = fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("read {}: {e}", path.display()))
            .replace("\r\n", "\n");
        assert_eq!(
            actual,
            expected,
            "{} drifted from the CFFI .proto schema (or the pinned protoc \
             changed); run the documented regeneration command",
            path.display()
        );
    }
}

#[test]
fn generated_code_is_lite() {
    for (rel, content) in generate() {
        if rel.ends_with(".pb.h") {
            assert!(
                content.contains("MessageLite"),
                "{rel} is not lite-runtime code; check optimize_for in the \
                 .proto sources"
            );
        }
    }
}

#[test]
#[ignore = "writes the checked-in generated protobuf sources"]
fn regenerate() {
    for (rel, content) in generate() {
        let path = pb_root().join(&rel);
        fs::create_dir_all(path.parent().unwrap()).expect("create pb dir");
        fs::write(&path, content).unwrap_or_else(|e| panic!("write {}: {e}", path.display()));
    }
}
