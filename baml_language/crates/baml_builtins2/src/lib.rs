//! Builtin `.baml` stub files for the compiler2 pipeline.
//!
//! All sources live under `baml_std/` and are embedded at compile time via
//! `include_str!` — no filesystem reads at runtime, works on both native and WASM.
//!
//! # Layout: folder tree = package + ns_* subfolders = namespace
//!
//! Each directory below `baml_std/` is a package. Sub-namespaces are expressed
//! via `ns_*` subdirectories, and namespace is derived from path segments at
//! runtime.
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
    /// `"ns_env/env.baml"`). Namespace is derived from `ns_*` segments.
    pub relative_path: &'static str,
    /// File contents embedded at compile time via `include_str!`.
    pub contents: &'static str,
}

impl BuiltinFile {
    /// Build the virtual path for this builtin file.
    /// e.g. `"<builtin>/baml/ns_env/env.baml"`.
    pub fn virtual_path(&self) -> String {
        format!("<builtin>/{}/{}", self.package, self.relative_path)
    }

    /// Derive the namespace path from `ns_*` segments in `relative_path`.
    /// e.g. `"ns_env/env.baml"` → `["env"]`, `"containers.baml"` → `[]`.
    pub fn namespace_path(&self) -> Vec<&str> {
        let segments: Vec<&str> = self.relative_path.split('/').collect();
        if segments.len() <= 1 {
            return vec![];
        }
        // Exclude the filename (last segment), filter ns_* from intermediates
        segments[..segments.len() - 1]
            .iter()
            .filter_map(|s| s.strip_prefix("ns_"))
            .collect()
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

        /// Every name a dependency edge may not use: the builtin packages
        /// (their names are language-fixed edges every package already has),
        /// the two source-level qualifiers `root` (the package's own root
        /// namespace) and `env` (environment variables), and, for now,
        /// [`RESERVED_USER_EDGE_UNTIL_WIRE_CARRIES_IDENTITY`].
        ///
        /// This is the single source of truth shared by the compiler's edge
        /// validation and runtime reflection's mount-alias check, so both
        /// reject exactly the same names.
        pub const RESERVED_EDGE_NAMES: &[&str] = &[
            $($pkg,)+
            "root",
            "env",
            RESERVED_USER_EDGE_UNTIL_WIRE_CARRIES_IDENTITY,
        ];
    };
}

stdlib_packages!(
    "baml",
    "reflect",
    "trace",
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
    "antigravity",
);

/// All builtin `.baml` files, in registration order. Namespaces derived from
/// `ns_*` folder segments in `relative_path`.
pub const ALL: &[BuiltinFile] = &[
    // --- Root namespace (no ns_* prefix) ---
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
    // --- Namespaced (ns_* folders) ---
    builtin!("baml", "ns_errors/errors.baml"),
    builtin!("baml", "ns_errors/unknown_error.baml"),
    builtin!("baml", "ns_errors/stack_trace.baml"),
    builtin!("baml", "ns_errors/error_context.baml"),
    builtin!("baml", "ns_panics/panics.baml"),
    builtin!("baml", "ns_env/env.baml"),
    builtin!("baml", "ns_io/io.baml"),
    builtin!("baml", "ns_io/read.baml"),
    builtin!("baml", "ns_io/write.baml"),
    builtin!("baml", "ns_http/http.baml"),
    builtin!("baml", "ns_http/server.baml"),
    builtin!("baml", "ns_events/events.baml"),
    builtin!("baml", "ns_sys/sys.baml"),
    builtin!("baml", "ns_fs/fs.baml"),
    builtin!("baml", "ns_path/path.baml"),
    builtin!("baml", "ns_archive/archive.baml"),
    builtin!("baml", "ns_glob/glob.baml"),
    builtin!("baml", "ns_hash/hash.baml"),
    builtin!("baml", "ns_net/net.baml"),
    builtin!("baml", "ns_media/media.baml"),
    builtin!("baml", "ns_regex/regex.baml"),
    builtin!("baml", "ns_json/json.baml"),
    builtin!("baml", "ns_yaml/yaml.baml"),
    builtin!("baml", "ns_toml/toml.baml"),
    builtin!("baml", "ns_csv/csv.baml"),
    builtin!("baml", "ns_sap/sap.baml"),
    builtin!("baml", "ns_ws/ws.baml"),
    builtin!("baml", "ns_iter/iter.baml"),
    builtin!("baml", "ns_future/future.baml"),
    builtin!("baml", "ns_spawn/spawn.baml"),
    builtin!("baml", "ns_sync/sync.baml"),
    builtin!("baml", "ns_host/host.baml"),
    builtin!("baml", "ns_time/duration.baml"),
    builtin!("baml", "ns_time/instant.baml"),
    builtin!("baml", "ns_time/timezone.baml"),
    builtin!("baml", "ns_time/plaintime.baml"),
    builtin!("baml", "ns_time/plaindate.baml"),
    builtin!("baml", "ns_time/plaindatetime.baml"),
    builtin!("baml", "ns_time/zoneddatetime.baml"),
    builtin!("baml", "ns_ops/bitwise.baml"),
    builtin!("baml", "ns_ops/comparison.baml"),
    builtin!("baml", "ns_ops/index.baml"),
    builtin!("baml", "ns_ops/math.baml"),
    builtin!("baml", "ns_random/random.baml"),
    builtin!("baml", "ns_crypto/errors.baml"),
    builtin!("baml", "ns_crypto/interfaces.baml"),
    builtin!("baml", "ns_crypto/aes_gcm_siv.baml"),
    builtin!("baml", "ns_crypto/chacha20poly1305.baml"),
    builtin!("baml", "ns_crypto/sha2.baml"),
    // --- reflect package ---
    builtin!("reflect", "reflect.baml"),
    builtin!("reflect", "type.baml"),
    builtin!("reflect", "kinds.baml"),
    builtin!("reflect", "ns_class/class.baml"),
    builtin!("reflect", "ns_enum/enum.baml"),
    builtin!("reflect", "ns_interface/interface.baml"),
    builtin!("reflect", "ns_function/function.baml"),
    builtin!("reflect", "ns_errors/errors.baml"),
    // --- trace package ---
    builtin!("trace", "trace.baml"),
    // --- testing package ---
    builtin!("testing", "types.baml"),
    builtin!("testing", "registry.baml"),
    builtin!("testing", "runners.baml"),
    // --- assert package ---
    builtin!("assert", "assert.baml"),
    // --- log package ---
    builtin!("log", "log.baml"),
    // --- ai package (specs, journal, runner, client interface) ---
    builtin!("ai", "ns_content/content.baml"),
    builtin!("ai", "ns_events/events.baml"),
    builtin!("ai", "journal.baml"),
    // Render-context surface (`ai.Context`, `ai.Role`, `ai.OutputFormat`,
    // `ai.ContextClient`) — the `ctx` object LLM prompt bodies touch.
    builtin!("ai", "context.baml"),
    builtin!("ai", "spec.baml"),
    builtin!("ai", "ns_tools/tools.baml"),
    builtin!("ai", "turn.baml"),
    builtin!("ai", "timeouts.baml"),
    builtin!("ai", "ns_wire/wire.baml"),
    builtin!("ai", "ns_clients/clients.baml"),
    builtin!("ai", "runner.baml"),
    builtin!("ai", "ns_stream/stream.baml"),
    builtin!("ai", "ns_errors/errors.baml"),
    builtin!("ai", "ns_internal/helpers.baml"),
    builtin!("ai", "ns_internal/harness.baml"),
    // Provider auth sys-ops (`ai.internal._gcp_*` / `ai.internal._aws_*`),
    // implemented in `crates/sys_auth`.
    builtin!("ai", "ns_internal/auth.baml"),
    // `ai.internal` is where the package's PRIVATE free functions live, so that
    // `baml describe ai` / `ai.wire` / `ai.errors` / `ai.clients` list only the
    // public surface. Each file backs the like-named public namespace.
    builtin!("ai", "ns_internal/media_output.baml"),
    builtin!("ai", "ns_internal/media_resolve.baml"),
    builtin!("ai", "ns_internal/wire.baml"),
    builtin!("ai", "ns_internal/clients.baml"),
    builtin!("ai", "ns_internal/http_errors.baml"),
    // Prompt-rendering plumbing shared by `ai.*` and the `prompt` tag desugar;
    // lives here; the render-context classes sit in ai/context.baml.
    builtin!("ai", "ns_internal/prompt.baml"),
    // --- provider client packages ---
    builtin!("openai", "decisions.baml"),
    builtin!("openai", "ns_internal/ns_decisions/decisions.baml"),
    builtin!("openai", "responses.baml"),
    builtin!("openai", "ns_internal/responses.baml"),
    builtin!("openai", "chat.baml"),
    builtin!("openai", "generic.baml"),
    builtin!("openai", "azure.baml"),
    builtin!("openai", "ollama.baml"),
    builtin!("openai", "openrouter.baml"),
    builtin!("openai", "images.baml"),
    builtin!("openai", "ns_internal/chat.baml"),
    builtin!("openai", "ns_internal/images.baml"),
    builtin!("openai", "ns_internal/structured.baml"),
    builtin!("anthropic", "messages.baml"),
    builtin!("typesafeai", "client.baml"),
    builtin!("typesafeai", "ns_internal/jev.baml"),
    builtin!("anthropic", "ns_internal/messages.baml"),
    builtin!("google", "gemini.baml"),
    builtin!("google", "vertex.baml"),
    builtin!("google", "ns_internal/gemini.baml"),
    builtin!("google", "ns_internal/vertex.baml"),
    builtin!("google", "ns_internal/auth.baml"),
    builtin!("aws", "bedrock.baml"),
    builtin!("aws", "ns_internal/bedrock.baml"),
    builtin!("aws", "ns_internal/auth.baml"),
    builtin!("vercel", "images.baml"),
    builtin!("vercel", "ns_internal/images.baml"),
    builtin!("claude_code", "cli.baml"),
    builtin!("claude_code", "ns_internal/cli.baml"),
    builtin!("claude_code", "ns_internal/content.baml"),
    builtin!("codex", "cli.baml"),
    builtin!("codex", "ns_internal/cli.baml"),
    builtin!("codex", "ns_internal/content.baml"),
    builtin!("antigravity", "cli.baml"),
    builtin!("antigravity", "ns_internal/cli.baml"),
    builtin!("antigravity", "ns_internal/content.baml"),
    // ai.mcp: MCP servers as ordinary ai tools (part of the ai package).
    builtin!("ai", "ns_mcp/mcp.baml"),
    builtin!("ai", "ns_internal/mcp.baml"),
];

/// `user`, reserved as an edge name ONLY to paper over a runtime limitation,
/// and to be released the moment that limitation is gone.
///
/// The name has no semantics in the language: it is the display default for a
/// package that declares no name, and nothing may branch on it. The runtime is
/// the problem. The wire still carries a package's identity as its *spelling*,
/// and the codec that reads a spelling back maps the literal string `user`
/// onto "this artifact's own package". So an edge named `user` would encode a
/// dependency's declarations as the emitting package's own, fusing two
/// identities into one. Nothing catches it: the spelling really is unique
/// within that world, so it is not a collision, and the fusion only shows up
/// later as a type from the wrong package.
///
/// Reserving the name makes that unrepresentable in the meantime. The moment
/// the wire addresses a package by identity rather than by name, this
/// reservation is dead weight and both it and the codec's `user` carve-out
/// must go. The test below fails loudly if the carve-out disappears first.
pub const RESERVED_USER_EDGE_UNTIL_WIRE_CARRIES_IDENTITY: &str = "user";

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

#[cfg(test)]
mod reserved_edge_name_tests {
    use super::*;

    /// The `user` reservation exists ONLY because the wire codec still maps
    /// that spelling onto the artifact's own package. When the codec stops
    /// doing that, this test fails, and the right response is to delete the
    /// reservation rather than to update the test: it is not a language rule
    /// and must not outlive its cause.
    #[test]
    fn user_is_reserved_only_while_the_wire_codec_claims_that_spelling() {
        assert!(
            RESERVED_EDGE_NAMES.contains(&RESERVED_USER_EDGE_UNTIL_WIRE_CARRIES_IDENTITY),
            "the edge name is unreserved while the wire codec still claims the spelling"
        );
        assert_eq!(
            baml_type::Package::from_name(baml_type::Name::new(
                RESERVED_USER_EDGE_UNTIL_WIRE_CARRIES_IDENTITY
            )),
            baml_type::Package::Local,
            "the wire codec no longer fuses this spelling into the artifact's own \
             package, so the reservation is dead weight: delete \
             RESERVED_USER_EDGE_UNTIL_WIRE_CARRIES_IDENTITY and drop it from \
             RESERVED_EDGE_NAMES"
        );
    }
}
