//! Embedded Go runtime packages (`baml_go/`, `baml_go/bamllib/`,
//! `baml_go/internal/cffi/`).
//!
//! Instead of requiring generated Go SDKs to depend on the external
//! `github.com/boundaryml/baml-go` and `github.com/boundaryml/baml-go/bamllib`
//! modules, every generated Go SDK embeds the runtime packages directly under
//! `<sdk_import_path>/baml_go/...` and rewrites internal imports to that prefix.

use std::path::PathBuf;

use crate::BAML_GO_MODULE;

const RUNTIME_FILES: &[(&str, &str)] = &[
    // baml_go
    ("baml_go/class.go", include_str!("../../baml_go/class.go")),
    (
        "baml_go/container.go",
        include_str!("../../baml_go/container.go"),
    ),
    (
        "baml_go/dynamic.go",
        include_str!("../../baml_go/dynamic.go"),
    ),
    ("baml_go/engine.go", include_str!("../../baml_go/engine.go")),
    ("baml_go/enum.go", include_str!("../../baml_go/enum.go")),
    (
        "baml_go/function.go",
        include_str!("../../baml_go/function.go"),
    ),
    (
        "baml_go/function_spec.go",
        include_str!("../../baml_go/function_spec.go"),
    ),
    (
        "baml_go/host_callable.go",
        include_str!("../../baml_go/host_callable.go"),
    ),
    (
        "baml_go/host_value.go",
        include_str!("../../baml_go/host_value.go"),
    ),
    (
        "baml_go/invocation.go",
        include_str!("../../baml_go/invocation.go"),
    ),
    ("baml_go/json.go", include_str!("../../baml_go/json.go")),
    ("baml_go/media.go", include_str!("../../baml_go/media.go")),
    (
        "baml_go/native_options.go",
        include_str!("../../baml_go/native_options.go"),
    ),
    (
        "baml_go/opaque_handle.go",
        include_str!("../../baml_go/opaque_handle.go"),
    ),
    (
        "baml_go/optional.go",
        include_str!("../../baml_go/optional.go"),
    ),
    (
        "baml_go/optional_arg.go",
        include_str!("../../baml_go/optional_arg.go"),
    ),
    ("baml_go/prompt.go", include_str!("../../baml_go/prompt.go")),
    (
        "baml_go/runtime.go",
        include_str!("../../baml_go/runtime.go"),
    ),
    ("baml_go/stream.go", include_str!("../../baml_go/stream.go")),
    ("baml_go/thrown.go", include_str!("../../baml_go/thrown.go")),
    ("baml_go/tuple.go", include_str!("../../baml_go/tuple.go")),
    (
        "baml_go/type_rows.go",
        include_str!("../../baml_go/type_rows.go"),
    ),
    ("baml_go/value.go", include_str!("../../baml_go/value.go")),
    (
        "baml_go/version.go",
        include_str!("../../baml_go/version.go"),
    ),
    // baml_go/bamllib
    (
        "baml_go/bamllib/bridge3.go",
        include_str!("../../baml_go/bamllib/bridge3.go"),
    ),
    (
        "baml_go/bamllib/canonical.go",
        include_str!("../../baml_go/bamllib/canonical.go"),
    ),
    (
        "baml_go/bamllib/handles.go",
        include_str!("../../baml_go/bamllib/handles.go"),
    ),
    (
        "baml_go/bamllib/capi.go",
        include_str!("../../baml_go/bamllib/capi.go"),
    ),
    (
        "baml_go/bamllib/capi_cgo.go",
        include_str!("../../baml_go/bamllib/capi_cgo.go"),
    ),
    (
        "baml_go/bamllib/capi_purego.go",
        include_str!("../../baml_go/bamllib/capi_purego.go"),
    ),
    (
        "baml_go/bamllib/capi_unsupported.go",
        include_str!("../../baml_go/bamllib/capi_unsupported.go"),
    ),
    (
        "baml_go/bamllib/cgotag_off.go",
        include_str!("../../baml_go/bamllib/cgotag_off.go"),
    ),
    (
        "baml_go/bamllib/cgotag_on.go",
        include_str!("../../baml_go/bamllib/cgotag_on.go"),
    ),
    (
        "baml_go/bamllib/codec.go",
        include_str!("../../baml_go/bamllib/codec.go"),
    ),
    (
        "baml_go/bamllib/describe.go",
        include_str!("../../baml_go/bamllib/describe.go"),
    ),
    (
        "baml_go/bamllib/doc.go",
        include_str!("../../baml_go/bamllib/doc.go"),
    ),
    (
        "baml_go/bamllib/dynamic.go",
        include_str!("../../baml_go/bamllib/dynamic.go"),
    ),
    (
        "baml_go/bamllib/forward.go",
        include_str!("../../baml_go/bamllib/forward.go"),
    ),
    (
        "baml_go/bamllib/hostfn.go",
        include_str!("../../baml_go/bamllib/hostfn.go"),
    ),
    (
        "baml_go/bamllib/hostvalue.go",
        include_str!("../../baml_go/bamllib/hostvalue.go"),
    ),
    (
        "baml_go/bamllib/instantiate.go",
        include_str!("../../baml_go/bamllib/instantiate.go"),
    ),
    (
        "baml_go/bamllib/library.go",
        include_str!("../../baml_go/bamllib/library.go"),
    ),
    (
        "baml_go/bamllib/program.go",
        include_str!("../../baml_go/bamllib/program.go"),
    ),
    (
        "baml_go/bamllib/sysops.go",
        include_str!("../../baml_go/bamllib/sysops.go"),
    ),
    (
        "baml_go/bamllib/typed.go",
        include_str!("../../baml_go/bamllib/typed.go"),
    ),
    (
        "baml_go/bamllib/wake_other.go",
        include_str!("../../baml_go/bamllib/wake_other.go"),
    ),
    (
        "baml_go/bamllib/wake_unix.go",
        include_str!("../../baml_go/bamllib/wake_unix.go"),
    ),
    // baml_go/internal/cffi
    (
        "baml_go/internal/cffi/baml_handle.pb.go",
        include_str!("../../baml_go/internal/cffi/baml_handle.pb.go"),
    ),
    (
        "baml_go/internal/cffi/baml_inbound.pb.go",
        include_str!("../../baml_go/internal/cffi/baml_inbound.pb.go"),
    ),
    (
        "baml_go/internal/cffi/baml_outbound.pb.go",
        include_str!("../../baml_go/internal/cffi/baml_outbound.pb.go"),
    ),
    (
        "baml_go/internal/cffi/baml_type.pb.go",
        include_str!("../../baml_go/internal/cffi/baml_type.pb.go"),
    ),
];

/// Package-local protobuf registries so multiple generated Go SDKs embedded in
/// the same Go binary never collide in `protoregistry.GlobalFiles` or
/// `protoregistry.GlobalTypes`.
const CFFI_REGISTRY_GO: &str = "\
package cffi

import \"google.golang.org/protobuf/reflect/protoregistry\"

var (
\tlocalFiles = new(protoregistry.Files)
\tlocalTypes = new(protoregistry.Types)
)
";

const PB_TYPE_BUILDER_MARKER: &str =
    "\tout := protoimpl.TypeBuilder{\n\t\tFile: protoimpl.DescBuilder{\n";
const PB_TYPE_BUILDER_LOCAL: &str = "\tout := protoimpl.TypeBuilder{\n\t\tTypeRegistry: localTypes,\n\t\tFile: protoimpl.DescBuilder{\n\t\t\tFileRegistry: localFiles,\n";

/// Rewrites Go `import` declarations targeting `github.com/boundaryml/baml-go`
/// (or its `/`-delimited subpackages) to `{sdk_import_path}/baml_go`, without
/// altering non-import code (such as BAML string literals) or unrelated module
/// paths that merely share a prefix (such as `github.com/boundaryml/baml-go-example`).
pub(crate) fn rewrite_runtime_imports(source: &str, sdk_import_path: &str) -> String {
    let embedded_root = format!("{sdk_import_path}/baml_go");
    let mut out = String::with_capacity(source.len());
    let mut in_import_block = false;

    for segment in source.split_inclusive('\n') {
        let (line, newline) = segment
            .strip_suffix('\n')
            .map_or((segment, ""), |l| (l, "\n"));
        let trimmed = line.trim();

        let rewrite_this_line = if in_import_block {
            if trimmed == ")" || trimmed.starts_with(')') {
                in_import_block = false;
                false
            } else {
                true
            }
        } else if let Some(rest) = trimmed.strip_prefix("import") {
            let after_kw = rest.trim_start();
            let valid_boundary = rest.is_empty()
                || rest.starts_with(|c: char| c.is_ascii_whitespace() || c == '(' || c == '"');
            if valid_boundary && after_kw.starts_with('(') {
                if !after_kw.contains(')') {
                    in_import_block = true;
                }
                after_kw.contains('"')
            } else {
                valid_boundary && after_kw.contains('"')
            }
        } else {
            false
        };

        if rewrite_this_line {
            out.push_str(&rewrite_import_line(line, &embedded_root));
        } else {
            out.push_str(line);
        }
        out.push_str(newline);
    }

    out
}

fn rewrite_import_line(line: &str, embedded_root: &str) -> String {
    // Strip any trailing line comment before looking for the quoted import spec
    // so comments mentioning the old module path are left untouched.
    let code_end = line.find("//").unwrap_or(line.len());
    let code = &line[..code_end];
    let Some(open) = code.find('"') else {
        return line.to_string();
    };
    let Some(rel_close) = code[open + 1..].find('"') else {
        return line.to_string();
    };
    let close = open + 1 + rel_close;
    let import_path = &code[open + 1..close];

    let rewritten = if import_path == BAML_GO_MODULE {
        embedded_root.to_string()
    } else if let Some(subpkg) = import_path.strip_prefix(&format!("{BAML_GO_MODULE}/")) {
        format!("{embedded_root}/{subpkg}")
    } else {
        return line.to_string();
    };

    let mut out = String::with_capacity(line.len() + rewritten.len());
    out.push_str(&line[..=open]);
    out.push_str(&rewritten);
    out.push_str(&line[close..]);
    out
}

/// Returns all embedded Go runtime files with internal `baml-go` imports
/// rewritten to `{sdk_import_path}/baml_go` and embedded `internal/cffi`
/// protobuf descriptors wired to package-local registries.
pub(crate) fn files(sdk_import_path: &str) -> Vec<(PathBuf, String)> {
    let mut out = Vec::with_capacity(RUNTIME_FILES.len() + 1);
    out.push((
        PathBuf::from("baml_go/internal/cffi/registry.go"),
        CFFI_REGISTRY_GO.to_string(),
    ));
    for &(path, content) in RUNTIME_FILES {
        let mut rewritten = rewrite_runtime_imports(content, sdk_import_path);
        if path.starts_with("baml_go/internal/cffi/") && path.ends_with(".pb.go") {
            let normalized = rewritten.replace("\r\n", "\n");
            assert!(
                normalized.contains(PB_TYPE_BUILDER_MARKER),
                "embedded {path} did not match expected protoimpl.TypeBuilder layout"
            );
            rewritten = normalized.replace(PB_TYPE_BUILDER_MARKER, PB_TYPE_BUILDER_LOCAL);
        }
        out.push((PathBuf::from(path), rewritten));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_cffi_uses_sdk_local_protobuf_registries() {
        let emitted = files("example.com/app/sdk_a");
        assert!(
            emitted
                .iter()
                .any(|(p, _)| p == &PathBuf::from("baml_go/internal/cffi/registry.go"))
        );
        let pb_files: Vec<_> = emitted
            .iter()
            .filter(|(p, _)| {
                p.to_string_lossy().starts_with("baml_go/internal/cffi/")
                    && p.to_string_lossy().ends_with(".pb.go")
            })
            .collect();
        assert_eq!(pb_files.len(), 4);
        for (path, content) in pb_files {
            assert!(
                content.contains("TypeRegistry: localTypes,"),
                "{} missing local TypeRegistry",
                path.display()
            );
            assert!(
                content.contains("FileRegistry: localFiles,"),
                "{} missing local FileRegistry",
                path.display()
            );
        }
    }

    #[test]
    fn rewrite_runtime_imports_respects_module_boundary_and_preserves_literals() {
        let src = r#"package sdk

import "github.com/boundaryml/baml-go"

import (
	"fmt"
	_bamllib "github.com/boundaryml/baml-go/bamllib"
	_native "github.com/boundaryml/baml-go-example/sdk/native"
)

func LiteralValue() string {
	return "github.com/boundaryml/baml-go"
}

func SubpkgLiteral() string {
	return "github.com/boundaryml/baml-go/bamllib"
}
"#;
        let rewritten = rewrite_runtime_imports(src, "github.com/boundaryml/baml-go-example/sdk");
        assert!(rewritten.contains("import \"github.com/boundaryml/baml-go-example/sdk/baml_go\""));
        assert!(
            rewritten
                .contains("_bamllib \"github.com/boundaryml/baml-go-example/sdk/baml_go/bamllib\"")
        );
        assert!(
            rewritten.contains("_native \"github.com/boundaryml/baml-go-example/sdk/native\""),
            "unrelated module sharing baml-go prefix was corrupted:\n{rewritten}"
        );
        assert!(
            rewritten.contains("return \"github.com/boundaryml/baml-go\""),
            "BAML string literal was unexpectedly rewritten:\n{rewritten}"
        );
        assert!(
            rewritten.contains("return \"github.com/boundaryml/baml-go/bamllib\""),
            "BAML string literal was unexpectedly rewritten:\n{rewritten}"
        );
    }
}
