pub struct BuiltinFile {
    pub package: &'static str,
    pub relative_path: &'static str,
    pub contents: &'static str,
}

impl BuiltinFile {
    pub fn virtual_path(&self) -> String {
        format!("<builtin>/{}/{}", self.package, self.relative_path)
    }

    pub fn namespace_path(&self) -> Vec<baml_base::Name> {
        baml_base::namespace::namespace_path(std::path::Path::new(self.relative_path))
    }
}

pub const PACKAGE_BAML: &str = "baml";
pub const BAML_STD_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/baml_std");

pub const BAML_KEYWORDS_YAML: &str = include_str!("../keyword_docs/baml_keywords.yaml");

pub const TS_KEYWORDS_YAML: &str = include_str!("../keyword_docs/ts_keywords.yaml");

mod language_docs;
pub use language_docs::{
    LanguageTopic, TypescriptCrosswalkTopic, has_describe_topic, language_topic,
    typescript_crosswalk_topic,
};

macro_rules! builtin {
    ($pkg:literal, $fs_path:literal) => {
        BuiltinFile {
            package: $pkg,
            relative_path: $fs_path,
            contents: include_str!(concat!("../baml_std/", $pkg, "/", $fs_path)),
        }
    };
}

pub struct BuiltinManifest {
    pub package: &'static str,
    pub contents: &'static str,
}

macro_rules! manifest {
    ($pkg:literal) => {
        BuiltinManifest {
            package: $pkg,
            contents: include_str!(concat!("../baml_std/", $pkg, "/baml.toml")),
        }
    };
}

macro_rules! stdlib_packages {
    ($($pkg:literal),+ $(,)?) => {
        pub const MANIFESTS: &[BuiltinManifest] = &[$(manifest!($pkg)),+];

        pub const STDLIB_PACKAGE_NAMES: &[&str] = &[$($pkg),+];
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
);

pub const ALL: &[BuiltinFile] = &[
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
    builtin!("baml", "glob/glob.baml"),
    builtin!("baml", "hash/hash.baml"),
    builtin!("baml", "net/net.baml"),
    builtin!("baml", "media/media.baml"),
    builtin!("baml", "regex/regex.baml"),
    builtin!("baml", "json/json.baml"),
    builtin!("baml", "yaml/yaml.baml"),
    builtin!("baml", "toml/toml.baml"),
    builtin!("baml", "csv/csv.baml"),
    builtin!("baml", "sap/sap.baml"),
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
    builtin!("reflect", "reflect.baml"),
    builtin!("reflect", "type.baml"),
    builtin!("reflect", "kinds.baml"),
    builtin!("reflect", "class/class.baml"),
    builtin!("reflect", "enum/enum.baml"),
    builtin!("reflect", "interface/interface.baml"),
    builtin!("reflect", "function/function.baml"),
    builtin!("reflect", "errors/errors.baml"),
    builtin!("trace", "trace.baml"),
    builtin!("testing", "types.baml"),
    builtin!("testing", "registry.baml"),
    builtin!("testing", "runners.baml"),
    builtin!("assert", "assert.baml"),
    builtin!("log", "log.baml"),
    builtin!("ai", "content/content.baml"),
    builtin!("ai", "events/events.baml"),
    builtin!("ai", "journal.baml"),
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
    builtin!("ai", "internal/auth.baml"),
    builtin!("ai", "internal/media_output.baml"),
    builtin!("ai", "internal/media_resolve.baml"),
    builtin!("ai", "internal/wire.baml"),
    builtin!("ai", "internal/clients.baml"),
    builtin!("ai", "internal/http_errors.baml"),
    builtin!("ai", "internal/prompt.baml"),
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
