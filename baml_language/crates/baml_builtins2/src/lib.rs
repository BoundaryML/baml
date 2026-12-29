//! Builtin `.baml` stub files for the compiler2 pipeline.
//!
//! All sources live under `baml_std/` and are embedded at compile time via
//! `include_str!` — no filesystem reads at runtime, works on both native and WASM.
//!
//! # Layout: a folder is a namespace
//!
//! Each directory below `baml_std/` is a package. A folder in a package is a
//! namespace, as in every other package.
//!
//! # Virtual path
//!
//! Builtin virtual path is `<builtin>/<package>/<relative_path>`. The HIR derives
//! package and namespace from path segments (see `baml_compiler2_hir::file_package`).

/// A builtin `.baml` file: package, path within package, and embedded contents.
pub struct BuiltinFile {
    /// Package name (e.g. `"baml"`).
    pub package: &'static str,
    /// Relative path within the package directory (e.g. `"containers.baml"`,
    /// `"env/env.baml"`). Its folders are its namespace.
    pub relative_path: &'static str,
    /// File contents embedded at compile time via `include_str!`.
    pub contents: &'static str,
}

impl BuiltinFile {
    /// Build the virtual path for this builtin file.
    /// e.g. `"<builtin>/baml/env/env.baml"`.
    pub fn virtual_path(&self) -> String {
        format!("<builtin>/{}/{}", self.package, self.relative_path)
    }

    /// The namespace of this file within its package.
    /// e.g. `"env/env.baml"` → `["env"]`, `"containers.baml"` → `[]`.
    pub fn namespace_path(&self) -> Vec<baml_base::Name> {
        baml_base::namespace::namespace_path(std::path::Path::new(self.relative_path))
    }
}

/// Package name for the main std package (baml types and namespaces).
pub const PACKAGE_BAML: &str = "baml";
/// Absolute path to the `baml_std/` source tree, captured at compile time via
/// `CARGO_MANIFEST_DIR`. Used by `baml_builtins2_codegen` to produce clickable
/// file paths in build-script diagnostic messages (stderr only, never in
/// generated code or committed artifacts).
pub const BAML_STD_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/baml_std");

/// YAML documentation for BAML language-reference topics, embedded at compile time.
pub const BAML_KEYWORDS_YAML: &str = include_str!("../keyword_docs/baml_keywords.yaml");

/// YAML crosswalk documentation for TypeScript/JS keywords, embedded at compile time.
pub const TS_KEYWORDS_YAML: &str = include_str!("../keyword_docs/ts_keywords.yaml");

mod language_docs;
pub use language_docs::{
    LanguageTopic, TypescriptCrosswalkTopic, has_describe_topic, language_topic,
    typescript_crosswalk_topic,
};

/// Builtin registration macro: package, relative virtual path, filesystem include path.
macro_rules! builtin {
    ($pkg:literal, $fs_path:literal) => {
        BuiltinFile {
            package: $pkg,
            relative_path: $fs_path,
            contents: include_str!(concat!("../baml_std/", $pkg, "/", $fs_path)),
        }
    };
}

/// A builtin package's `baml.toml`, embedded at compile time.
///
/// The stdlib describes its own package graph the way every package does:
/// `[package]` names the package and `[dependencies]` lists the packages it
/// reaches, by the name it spells them with. The loader
/// (`baml_db::ProjectDatabase::ensure_stdlib_sources`) builds the stdlib
/// roots and their edges from these, so no compiler code names a stdlib
/// package or hardcodes its dependencies.
pub struct BuiltinManifest {
    /// Package name (the directory under `baml_std/`).
    pub package: &'static str,
    /// The manifest text.
    pub contents: &'static str,
}

/// Manifest registration macro: package directory under `baml_std/`.
macro_rules! manifest {
    ($pkg:literal) => {
        BuiltinManifest {
            package: $pkg,
            contents: include_str!(concat!("../baml_std/", $pkg, "/baml.toml")),
        }
    };
}

/// Declares the builtin packages once and derives every per-package table
/// from that single list.
///
/// The name tables are separate constants rather than projections of [`ALL`]
/// or [`MANIFESTS`] on purpose: `ALL` embeds every stdlib source file, so
/// reading package names off it would link the whole stdlib text into
/// binaries (like the pack host) that only need the names.
macro_rules! stdlib_packages {
    ($($pkg:literal),+ $(,)?) => {
        /// Every builtin package's manifest. One entry per package directory,
        /// in the order the packages first appear in [`ALL`]; the files of a
        /// package listed here are the `ALL` entries with that `package`.
        pub const MANIFESTS: &[BuiltinManifest] = &[$(manifest!($pkg)),+];

        /// The standard-library / builtin package names, in [`MANIFESTS`]
        /// order.
        ///
        /// This is the single authoritative answer to "which packages ship as
        /// builtins"; a test keeps it equal to the packages contributing files
        /// to [`ALL`], in first-appearance order.
        ///
        /// Every such package is a compiler-build constant (no user file can
        /// contribute to it), so each one's typed `PackageInterface` is a pure
        /// function of stdlib source + compiler code. That is the soundness
        /// foundation for caching it under the compiler fingerprint and seeding
        /// it back (B-694). Callers that serialize per-package data key it in a
        /// sorted map, so the order here never leaks into stored bytes.
        pub const STDLIB_PACKAGE_NAMES: &[&str] = &[$($pkg),+];
    };
}

stdlib_packages!(
    "baml",
    "reflect",
    "trace",
    "sap",
    "testing",
    "assert",
    "log",
    "ai",
    "openai",
    "anthropic",
    "typesafeai",
    "google",
    "aws",
    "vercel",
    "claude_code",
    "codex",
);

/// All builtin `.baml` files, in registration order.
pub const ALL: &[BuiltinFile] = &[
    // --- Root namespace ---
    builtin!("baml", "containers.baml"),
    builtin!("baml", "sortable.baml"),
    builtin!("baml", "conversions.baml"),
    builtin!("baml", "hashing.baml"),
    builtin!("baml", "core.baml"),
    builtin!("baml", "int.baml"),
    builtin!("baml", "bigint.baml"),
    builtin!("baml", "float.baml"),
    builtin!("baml", "bool.baml"),
    builtin!("baml", "null.baml"),
    builtin!("baml", "string.baml"),
    builtin!("baml", "uint8array.baml"),
    // --- Namespaced ---
    builtin!("baml", "errors/errors.baml"),
    builtin!("baml", "errors/unknown_error.baml"),
    builtin!("baml", "errors/stack_trace.baml"),
    builtin!("baml", "errors/error_context.baml"),
    builtin!("baml", "panics/panics.baml"),
    builtin!("baml", "env/env.baml"),
    builtin!("baml", "io/io.baml"),
    builtin!("baml", "io/read.baml"),
    builtin!("baml", "io/write.baml"),
    builtin!("baml", "http/http.baml"),
    builtin!("baml", "http/server.baml"),
    builtin!("baml", "events/events.baml"),
    builtin!("baml", "sys/sys.baml"),
    builtin!("baml", "fs/fs.baml"),
    builtin!("baml", "path/path.baml"),
    builtin!("baml", "archive/archive.baml"),
    builtin!("baml", "ast/ast.baml"),
    builtin!("baml", "ast/expand.baml"),
    builtin!("baml", "comptime/comptime.baml"),
    builtin!("baml", "glob/glob.baml"),
    builtin!("baml", "hash/hash.baml"),
    builtin!("baml", "net/net.baml"),
    builtin!("baml", "media/media.baml"),
    builtin!("baml", "regex/regex.baml"),
    builtin!("baml", "json/json.baml"),
    builtin!("baml", "json/schema.baml"),
    builtin!("baml", "json/tags.baml"),
    builtin!("baml", "yaml/yaml.baml"),
    builtin!("baml", "toml/toml.baml"),
    builtin!("baml", "csv/csv.baml"),
    builtin!("baml", "ws/ws.baml"),
    builtin!("baml", "url/url.baml"),
    builtin!("baml", "iter/iter.baml"),
    builtin!("baml", "future/future.baml"),
    builtin!("baml", "spawn/spawn.baml"),
    builtin!("baml", "sync/sync.baml"),
    builtin!("baml", "host/host.baml"),
    builtin!("baml", "time/duration.baml"),
    builtin!("baml", "time/instant.baml"),
    builtin!("baml", "time/timezone.baml"),
    builtin!("baml", "time/plaintime.baml"),
    builtin!("baml", "time/plaindate.baml"),
    builtin!("baml", "time/plaindatetime.baml"),
    builtin!("baml", "time/zoneddatetime.baml"),
    builtin!("baml", "ops/bitwise.baml"),
    builtin!("baml", "ops/comparison.baml"),
    builtin!("baml", "ops/index.baml"),
    builtin!("baml", "ops/math.baml"),
    builtin!("baml", "random/random.baml"),
    builtin!("baml", "crypto/errors.baml"),
    builtin!("baml", "crypto/interfaces.baml"),
    builtin!("baml", "crypto/aes_gcm_siv.baml"),
    builtin!("baml", "crypto/chacha20poly1305.baml"),
    builtin!("baml", "crypto/sha2.baml"),
    builtin!("baml", "crypto/hmac.baml"),
    builtin!("baml", "crypto/rsa.baml"),
    // --- reflect package ---
    builtin!("reflect", "reflect.baml"),
    builtin!("reflect", "tags.baml"),
    builtin!("reflect", "type.baml"),
    builtin!("reflect", "kinds.baml"),
    builtin!("reflect", "class/class.baml"),
    builtin!("reflect", "enum/enum.baml"),
    builtin!("reflect", "interface/interface.baml"),
    builtin!("reflect", "function/function.baml"),
    builtin!("reflect", "primitive/primitive.baml"),
    builtin!("reflect", "errors/errors.baml"),
    // --- trace package ---
    builtin!("trace", "trace.baml"),
    builtin!("trace", "tags.baml"),
    // --- sap package ---
    builtin!("sap", "sap.baml"),
    builtin!("sap", "model.baml"),
    builtin!("sap", "match_string.baml"),
    builtin!("sap", "coerce.baml"),
    builtin!("sap", "tags.baml"),
    builtin!("sap", "stream/tags.baml"),
    builtin!("sap", "from_llm_output.baml"),
    // --- testing package ---
    builtin!("testing", "types.baml"),
    builtin!("testing", "registry.baml"),
    builtin!("testing", "runners.baml"),
    // --- assert package ---
    builtin!("assert", "assert.baml"),
    // --- log package ---
    builtin!("log", "log.baml"),
    // --- ai package (specs, journal, runner, client interface) ---
    builtin!("ai", "content/content.baml"),
    builtin!("ai", "events/events.baml"),
    builtin!("ai", "journal.baml"),
    // Render-context surface (`ai.Context`, `ai.Role`, `ai.OutputFormat`,
    // `ai.ContextClient`) — the `ctx` object prompt templates touch.
    builtin!("ai", "context.baml"),
    builtin!("ai", "spec.baml"),
    builtin!("ai", "tools/tools.baml"),
    builtin!("ai", "turn.baml"),
    builtin!("ai", "timeouts.baml"),
    builtin!("ai", "wire/wire.baml"),
    builtin!("ai", "clients/clients.baml"),
    builtin!("ai", "runner.baml"),
    builtin!("ai", "stream/stream.baml"),
    builtin!("ai", "errors/errors.baml"),
    builtin!("ai", "internal/helpers.baml"),
    builtin!("ai", "internal/harness.baml"),
    // Pure-BAML provider authentication (`ai.internal._aws_*`, `ai.internal._gcp_*`,
    // `ai.internal._describe_unreadable_credential_file`).
    builtin!("ai", "internal/auth_aws.baml"),
    builtin!("ai", "internal/auth_gcp.baml"),
    // `ai.internal` is where the package's PRIVATE free functions live, so that
    // `baml describe ai` / `ai.wire` / `ai.errors` / `ai.clients` list only the
    // public surface. Each file backs the like-named public namespace.
    builtin!("ai", "internal/media_output.baml"),
    builtin!("ai", "internal/media_resolve.baml"),
    builtin!("ai", "internal/wire.baml"),
    builtin!("ai", "internal/clients.baml"),
    builtin!("ai", "internal/http_errors.baml"),
    // Prompt-rendering plumbing shared by `ai.*` and the `prompt` tag desugar;
    // lives here; the render-context classes sit in ai/context.baml.
    builtin!("ai", "internal/output_format.baml"),
    builtin!("ai", "internal/prompt.baml"),
    builtin!("ai", "internal/prompt_assemble.baml"),
    // --- provider client packages ---
    builtin!("openai", "decisions.baml"),
    builtin!("openai", "internal/decisions/decisions.baml"),
    builtin!("openai", "responses.baml"),
    builtin!("openai", "internal/responses.baml"),
    builtin!("openai", "chat.baml"),
    builtin!("openai", "generic.baml"),
    builtin!("openai", "azure.baml"),
    builtin!("openai", "ollama.baml"),
    builtin!("openai", "openrouter.baml"),
    builtin!("openai", "images.baml"),
    builtin!("openai", "internal/chat.baml"),
    builtin!("openai", "internal/images.baml"),
    builtin!("openai", "internal/structured.baml"),
    builtin!("anthropic", "messages.baml"),
    builtin!("typesafeai", "client.baml"),
    builtin!("typesafeai", "internal/jev.baml"),
    builtin!("anthropic", "internal/messages.baml"),
    builtin!("google", "gemini.baml"),
    builtin!("google", "vertex.baml"),
    builtin!("google", "internal/gemini.baml"),
    builtin!("google", "internal/vertex.baml"),
    builtin!("google", "internal/auth.baml"),
    builtin!("aws", "bedrock.baml"),
    builtin!("aws", "internal/bedrock.baml"),
    builtin!("aws", "internal/auth.baml"),
    builtin!("vercel", "images.baml"),
    builtin!("vercel", "internal/images.baml"),
    builtin!("claude_code", "cli.baml"),
    builtin!("claude_code", "internal/cli.baml"),
    builtin!("claude_code", "internal/content.baml"),
    builtin!("codex", "cli.baml"),
    builtin!("codex", "internal/cli.baml"),
    builtin!("codex", "internal/content.baml"),
    // ai.mcp: MCP servers as ordinary ai tools (part of the ai package).
    builtin!("ai", "mcp/mcp.baml"),
    builtin!("ai", "internal/mcp.baml"),
];

#[cfg(test)]
mod package_inventory_tests {
    use super::*;

    #[test]
    fn manifests_match_registered_packages_in_first_appearance_order() {
        let mut registered = Vec::new();
        for file in ALL {
            if !registered.contains(&file.package) {
                registered.push(file.package);
            }
        }
        assert_eq!(STDLIB_PACKAGE_NAMES, registered.as_slice());
    }

    #[test]
    fn developer_docs_cover_every_stdlib_package() {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct DocsPackages {
            packages: Vec<String>,
        }

        let mut docs: DocsPackages = serde_yaml::from_str(include_str!(
            "../../../../typescript2/app-developer-docs/content-data/reference/stdlib-packages.yaml"
        ))
        .expect("valid developer docs package inventory");
        let mut packages = STDLIB_PACKAGE_NAMES.to_vec();
        docs.packages.sort_unstable();
        packages.sort_unstable();
        assert_eq!(
            docs.packages, packages,
            "update the developer docs package inventory when builtin packages change"
        );
    }
}
