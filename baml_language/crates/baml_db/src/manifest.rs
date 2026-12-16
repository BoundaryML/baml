//! Typed deserialization of the project manifest, `baml.toml`.
//!
//! One set of serde structs for every consumer — the CLI (`[scripts]`,
//! `[bridge.*]`, `[test]`), the project loaders (`[package]`,
//! `[dependencies]`), and the stdlib installer, which reads the embedded
//! stdlib packages' own manifests to build their dependency graph. Parsing
//! the same way everywhere is what keeps "what a package is" single-sourced.
//!
//! Design notes:
//! - **Warn on unknown fields, don't deny.** serde has no built-in "warn",
//!   so each table that should surface typos carries a `#[serde(flatten)]`
//!   catch-all map; [`unknown_field_warnings`] turns those into advisories.
//!   `deny_unknown_fields` would hard-error (breaking forward-compat
//!   manifests) and the default would silently swallow typos — the
//!   catch-all is the middle ground. (`flatten` and `deny_unknown_fields`
//!   are mutually exclusive anyway.)
//! - **`toml::Spanned` for diagnostics.** Bridge field values are wrapped
//!   in `Spanned<String>` so bridge validation can point a diagnostic at
//!   the exact byte range of an offending value.

use indexmap::IndexMap;
use serde::Deserialize;
use toml::Spanned;

/// The whole `baml.toml`.
#[derive(Debug, Deserialize)]
pub struct BamlToml {
    /// `[package]`. Optional at the type level so the lenient
    /// introspection / `[scripts]` paths can parse a manifest that hasn't
    /// declared a package; the strict loader still requires it (see
    /// [`package_name`]).
    pub package: Option<Package>,

    /// `[dependencies]` — the packages this package reaches, keyed by the
    /// name it spells them with. Cargo's shape: the key is the edge name.
    #[serde(default)]
    pub dependencies: IndexMap<String, DependencySpec>,

    /// `[scripts]` — cargo-style aliases for `baml run`.
    #[serde(default)]
    pub scripts: IndexMap<String, Script>,

    /// `[bridge.<name>]` subtables. The table key is the bridge name.
    ///
    /// `[bridge]` also hosts publisher telemetry keys (`build`, `env_var_names`,
    /// `on_initial_telemetry_failure`, `initial_telemetry_warning_message`,
    /// `http_bodies`), which [`BridgeTable`] skips so `btel_settings` owns
    /// their validation.
    #[serde(default)]
    pub bridge: BridgeTable,

    /// `[test]` — saved `baml test` invocations.
    #[serde(default)]
    pub test: TestManifest,

    /// Stray top-level keys. Captured (not denied) so typos surface as
    /// warnings and forward-compatible manifests still load.
    #[serde(flatten)]
    pub unknown: IndexMap<String, toml::Value>,
}

/// Test profiles deliberately store argv rather than duplicating the test
/// command's option schema. They are parsed by clap at invocation time.
#[derive(Debug, Default, Deserialize)]
pub struct TestManifest {
    /// Profile used by bare `baml test`. No profile is applied when absent.
    pub default: Option<String>,

    /// `[test.profiles.<name>]` tables.
    #[serde(default)]
    pub profiles: IndexMap<String, TestProfileManifest>,

    /// `[test.incremental]`: what the project vouches for about its tests,
    /// which `baml test` then need not prove when it narrows to a change.
    #[serde(default)]
    pub incremental: TestIncrementalManifest,

    #[serde(flatten)]
    pub unknown: IndexMap<String, toml::Value>,
}

#[derive(Debug, Deserialize)]
pub struct TestProfileManifest {
    /// Argument vector passed through the ordinary `baml test` parser. This is
    /// intentionally an array, never a shell command string.
    #[serde(default)]
    pub args: Vec<String>,

    #[serde(flatten)]
    pub unknown: IndexMap<String, toml::Value>,
}

#[derive(Debug, Default, Deserialize)]
pub struct TestIncrementalManifest {
    /// Tests never affect each other through globals: each global's value is
    /// what its own initializer built, and nothing changes it afterwards.
    #[serde(default)]
    pub assume_isolated_globals: bool,

    /// Effects (`FsRead`, `Clock`, `Process`, ...) that incremental selection
    /// ignores: no test runs on every run, shares external state, or reads the
    /// sources because of them.
    #[serde(default)]
    pub ignore_effects: Vec<String>,

    #[serde(flatten)]
    pub unknown: IndexMap<String, toml::Value>,
}

/// Top-level keys owned outside the compiler's manifest model, preserved in
/// [`BamlToml::unknown`].
/// The wrapper reads `toolchain` to choose the executable; the CLI's cloud
/// configuration reads `boundary`; `btel_settings` / `baml_exec` read `pack`.
const KNOWN_UNHANDLED_TOP_LEVEL_KEYS: &[&str] = &["toolchain", "boundary", "pack"];

#[derive(Debug, Deserialize)]
pub struct Package {
    /// `[package].name`. Optional here so a missing name produces our own
    /// guidance-rich error rather than a bare serde "missing field".
    pub name: Option<String>,

    /// `[package].prelude` — stdlib-only: the package is implicitly reachable
    /// from every package, under its own name, with no `[dependencies]`
    /// entry. The installer honors it for embedded stdlib manifests only; a
    /// user manifest setting it is warned about and ignored.
    #[serde(default)]
    pub prelude: bool,

    /// `[package].version`: the version the package claims to be.
    pub version: Option<String>,

    /// `[package].organization`: who the package claims to be published by.
    pub organization: Option<String>,

    /// `[package].registry`: URL of the package repository the package claims
    /// to be published on. The default repository when omitted.
    pub registry: Option<String>,

    #[serde(flatten)]
    pub unknown: IndexMap<String, toml::Value>,
}

/// A `[scripts]` entry. Mirrors Cargo's `[alias]`: a bare string is
/// whitespace-tokenized, an array is taken verbatim (so values can contain
/// spaces).
#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub enum Script {
    /// `dev = "-f main"` — split on whitespace.
    Line(String),
    /// `dev = ["-f", "main"]` — each element is one argument.
    Tokens(Vec<String>),
}

impl Script {
    /// Expand into `baml run` argument tokens.
    pub fn tokens(&self) -> Vec<String> {
        match self {
            Script::Line(s) => s.split_whitespace().map(str::to_string).collect(),
            Script::Tokens(t) => t.clone(),
        }
    }
}

/// One `[dependencies]` entry.
///
/// Only path dependencies exist: `x = { path = "../x" }`, resolved relative
/// to the directory holding this manifest. The edge name is the table key.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct DependencySpec {
    pub path: String,

    #[serde(flatten)]
    pub unknown: IndexMap<String, toml::Value>,
}

/// Reserved keys directly under `[bridge]` owned by `btel_settings` rather
/// than named `[bridge.<name>]` bridge definitions.
pub const RESERVED_BRIDGE_KEYS: &[&str] = &[
    "on_initial_telemetry_failure",
    "initial_telemetry_warning_message",
    "http_bodies",
    "build",
    "env_var_names",
    "gc",
];

/// Parsed `[bridge]` section, separating named `[bridge.<name>]` bridge
/// definitions from publisher telemetry keys (`build`, `env_var_names`, and
/// scalar telemetry settings) owned by `btel_settings`.
#[derive(Debug, Default)]
pub struct BridgeTable {
    pub entries: IndexMap<String, Spanned<BridgeManifest>>,
}

impl std::ops::Deref for BridgeTable {
    type Target = IndexMap<String, Spanned<BridgeManifest>>;

    fn deref(&self) -> &Self::Target {
        &self.entries
    }
}

impl<'a> IntoIterator for &'a BridgeTable {
    type Item = (&'a String, &'a Spanned<BridgeManifest>);
    type IntoIter = indexmap::map::Iter<'a, String, Spanned<BridgeManifest>>;

    fn into_iter(self) -> Self::IntoIter {
        self.entries.iter()
    }
}

enum BridgeTableValue {
    Table(Box<BridgeManifest>),
    NonTable,
}

impl<'de> Deserialize<'de> for BridgeTableValue {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        struct ValueVisitor;

        impl<'de> serde::de::Visitor<'de> for ValueVisitor {
            type Value = BridgeTableValue;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a bridge subtable or telemetry setting value")
            }

            fn visit_map<A>(self, map: A) -> Result<Self::Value, A::Error>
            where
                A: serde::de::MapAccess<'de>,
            {
                let manifest =
                    BridgeManifest::deserialize(serde::de::value::MapAccessDeserializer::new(map))?;
                Ok(BridgeTableValue::Table(Box::new(manifest)))
            }

            fn visit_bool<E>(self, _: bool) -> Result<Self::Value, E> {
                Ok(BridgeTableValue::NonTable)
            }

            fn visit_i64<E>(self, _: i64) -> Result<Self::Value, E> {
                Ok(BridgeTableValue::NonTable)
            }

            fn visit_u64<E>(self, _: u64) -> Result<Self::Value, E> {
                Ok(BridgeTableValue::NonTable)
            }

            fn visit_f64<E>(self, _: f64) -> Result<Self::Value, E> {
                Ok(BridgeTableValue::NonTable)
            }

            fn visit_str<E>(self, _: &str) -> Result<Self::Value, E> {
                Ok(BridgeTableValue::NonTable)
            }

            fn visit_string<E>(self, _: String) -> Result<Self::Value, E> {
                Ok(BridgeTableValue::NonTable)
            }

            fn visit_seq<A>(self, mut seq: A) -> Result<Self::Value, A::Error>
            where
                A: serde::de::SeqAccess<'de>,
            {
                while seq.next_element::<serde::de::IgnoredAny>()?.is_some() {}
                Ok(BridgeTableValue::NonTable)
            }
        }

        deserializer.deserialize_any(ValueVisitor)
    }
}

impl<'de> Deserialize<'de> for BridgeTable {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        struct TableVisitor;

        impl<'de> serde::de::Visitor<'de> for TableVisitor {
            type Value = BridgeTable;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a [bridge] table")
            }

            fn visit_map<A>(self, mut map: A) -> Result<Self::Value, A::Error>
            where
                A: serde::de::MapAccess<'de>,
            {
                let mut entries = IndexMap::new();
                while let Some(key) = map.next_key::<String>()? {
                    if RESERVED_BRIDGE_KEYS.contains(&key.as_str()) {
                        let _ = map.next_value::<serde::de::IgnoredAny>()?;
                        continue;
                    }
                    let spanned = map.next_value::<Spanned<BridgeTableValue>>()?;
                    let span = spanned.span();
                    if let BridgeTableValue::Table(manifest) = spanned.into_inner() {
                        entries.insert(key, Spanned::new(span, *manifest));
                    }
                }
                Ok(BridgeTable { entries })
            }
        }

        deserializer.deserialize_map(TableVisitor)
    }
}

/// `[bridge.<name>]` — bridge or deployment recipe configuration. Values are
/// kept as spanned values here; validation (and the spans for any diagnostics)
/// is performed by `generate.rs`, so non-bridge tooling never needs to know
/// bridge rules.
#[derive(Debug, Deserialize)]
pub struct BridgeManifest {
    /// Target SDK language (e.g. `"python"`, `"python/pydantic"`,
    /// `"typescript/node"`, `"go"`, `"rust"`). Mutually exclusive with `recipe`.
    pub language: Option<Spanned<String>>,

    /// Deployment/runtime recipe (e.g. `"cloudflare-workers"`). Mutually
    /// exclusive with `language`.
    pub recipe: Option<Spanned<String>>,

    /// Destination directory the bridge writes into, resolved relative to the
    /// project root. Defaults to the project root for language bridges.
    #[serde(default)]
    pub destination: Option<String>,

    /// Optional subset of functions to expose (used by recipes). When omitted,
    /// recipes export all root-package functions.
    #[serde(default)]
    pub functions: Vec<Spanned<String>>,

    /// e.g. `"preserve-case"`, `"language"`. Required for language bridges.
    pub naming_convention: Option<Spanned<String>>,

    /// Import path of the generated SDK root. Required only by Go because
    /// generated subpackages must import one another by module path.
    pub sdk_import_path: Option<Spanned<String>>,

    /// Name of the generated SDK in the target language's terms (a dotted
    /// Python import path, a Go package, a Rust crate, a TypeScript
    /// directory). Also names the directory under `destination`. Defaults to
    /// `baml_sdk`.
    pub package_name: Option<Spanned<String>>,

    /// Maximum non-null union arity represented as a closed generated Go
    /// union. Larger unions use `any`. Go-only; defaults to 3.
    pub max_typed_union_arity: Option<Spanned<i64>>,

    #[serde(flatten)]
    pub unknown: IndexMap<String, toml::Value>,
}

/// Parse `baml.toml` text into the typed manifest.
pub fn parse(content: &str) -> Result<BamlToml, toml::de::Error> {
    toml::from_str(content)
}

/// Why a manifest's `[package].name` could not be resolved.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ManifestError {
    #[error(
        "{path}: missing `[package]` table.\nAdd:\n\n    [package]\n    name = \"<your-project-name>\"\n"
    )]
    MissingPackageTable { path: std::path::PathBuf },
    #[error("{path}: `[package]` is missing `name = \"<your-project-name>\"`.")]
    MissingPackageName { path: std::path::PathBuf },
    #[error("{path}: `[package].name` cannot be empty.")]
    EmptyPackageName { path: std::path::PathBuf },
    #[error(
        "{path}: `[dependencies]` is not supported in a project manifest yet: package imports are \
         pending a design pass. Remove the table; a project reaches the standard library implicitly."
    )]
    DependenciesUnsupported { path: std::path::PathBuf },
    #[error(
        "{path}: `[package].prelude` is reserved for the standard library's own manifests. Remove it."
    )]
    PreludeUnsupported { path: std::path::PathBuf },
}

/// Refuse the manifest tables only the standard library's own manifests may
/// carry (`[package].prelude`). Path `[dependencies]` are allowed so user
/// packages can compose local BAML libraries.
pub fn reject_stdlib_only_tables(
    manifest: &BamlToml,
    toml_path: &std::path::Path,
) -> Result<(), ManifestError> {
    if manifest
        .package
        .as_ref()
        .is_some_and(|package| package.prelude)
    {
        return Err(ManifestError::PreludeUnsupported {
            path: toml_path.to_path_buf(),
        });
    }
    Ok(())
}

/// Resolve and validate `[package].name`, reproducing the Cargo-style rule
/// that a manifest, once written, must name its package. Returns the name so
/// `baml pack` can reuse it for artifact naming.
pub fn package_name(
    manifest: &BamlToml,
    toml_path: &std::path::Path,
) -> Result<String, ManifestError> {
    let package = manifest
        .package
        .as_ref()
        .ok_or_else(|| ManifestError::MissingPackageTable {
            path: toml_path.to_path_buf(),
        })?;
    let name = package
        .name
        .as_ref()
        .ok_or_else(|| ManifestError::MissingPackageName {
            path: toml_path.to_path_buf(),
        })?;
    if name.trim().is_empty() {
        return Err(ManifestError::EmptyPackageName {
            path: toml_path.to_path_buf(),
        });
    }
    Ok(name.clone())
}

/// What the manifest claims the package is (BEP-085): `[package]`'s name,
/// version, organization and registry, as written. A blank value claims
/// nothing, the same as an omitted one.
pub fn claimed_identity(manifest: &BamlToml) -> baml_base::ClaimedIdentity {
    let stated = |value: &Option<String>| {
        value
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned)
    };
    manifest
        .package
        .as_ref()
        .map(|package| baml_base::ClaimedIdentity {
            registry: stated(&package.registry),
            organization: stated(&package.organization),
            name: stated(&package.name),
            version: stated(&package.version),
        })
        .unwrap_or_default()
}

/// Human-readable warnings for keys we didn't recognize, so a typo
/// (`[scriptz]`, `nmae = ...`, `outpt_type = ...`) surfaces instead of being
/// silently ignored. Each warning is non-fatal — forward-compatible
/// manifests must still load.
pub fn unknown_field_warnings(manifest: &BamlToml) -> Vec<String> {
    let mut warnings = Vec::new();
    for key in manifest.unknown.keys() {
        if KNOWN_UNHANDLED_TOP_LEVEL_KEYS.contains(&key.as_str()) {
            continue;
        }
        warnings.push(format!(
            "ignoring unrecognized top-level key `{key}` in baml.toml"
        ));
    }
    if let Some(pkg) = &manifest.package {
        for key in pkg.unknown.keys() {
            warnings.push(format!("ignoring unrecognized key `{key}` in [package]"));
        }
    }
    for (name, dependency) in &manifest.dependencies {
        for key in dependency.unknown.keys() {
            warnings.push(format!(
                "ignoring unrecognized key `{key}` in [dependencies.{name}]"
            ));
        }
    }
    for (name, bridge) in &manifest.bridge {
        for key in bridge.get_ref().unknown.keys() {
            warnings.push(format!(
                "ignoring unrecognized key `{key}` in [bridge.{name}]"
            ));
        }
    }
    for key in manifest.test.unknown.keys() {
        warnings.push(format!("ignoring unrecognized key `{key}` in [test]"));
    }
    for key in manifest.test.incremental.unknown.keys() {
        warnings.push(format!(
            "ignoring unrecognized key `{key}` in [test.incremental]"
        ));
    }
    for (name, profile) in &manifest.test.profiles {
        for key in profile.unknown.keys() {
            warnings.push(format!(
                "ignoring unrecognized key `{key}` in [test.profiles.{name}]"
            ));
        }
    }
    warnings
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_package_and_scripts() {
        let m = parse("[package]\nname = \"app\"\n[scripts]\ndev = \"-f main\"\n").unwrap();
        assert_eq!(m.package.unwrap().name.as_deref(), Some("app"));
        assert_eq!(m.scripts["dev"].tokens(), vec!["-f", "main"]);
    }

    #[test]
    fn claimed_identity_reads_the_package_table() {
        let m = parse(
            "[package]\nname = \"app\"\nversion = \"1.2.0\"\norganization = \"acme\"\n\
             registry = \"https://packages.example.com\"\n",
        )
        .unwrap();
        assert!(unknown_field_warnings(&m).is_empty());
        assert_eq!(
            claimed_identity(&m),
            baml_base::ClaimedIdentity {
                registry: Some("https://packages.example.com".to_owned()),
                organization: Some("acme".to_owned()),
                name: Some("app".to_owned()),
                version: Some("1.2.0".to_owned()),
            }
        );
        let blank = parse("[package]\nname = \"app\"\nversion = \" \"\n").unwrap();
        assert_eq!(claimed_identity(&blank).version, None);
        assert_eq!(
            claimed_identity(&parse("[scripts]\n").unwrap()),
            baml_base::ClaimedIdentity::default()
        );
    }

    #[test]
    fn parses_path_dependencies_by_edge_name() {
        let m = parse(
            "[package]\nname = \"app\"\nprelude = true\n\
             [dependencies]\nutil = { path = \"../util\" }\n",
        )
        .unwrap();
        assert!(m.package.as_ref().unwrap().prelude);
        assert_eq!(m.dependencies["util"].path, "../util");
    }

    #[test]
    fn script_array_form_preserves_spaces() {
        let m = parse("[scripts]\ng = [\"--name\", \"Ada Lovelace\"]\n").unwrap();
        assert_eq!(m.scripts["g"].tokens(), vec!["--name", "Ada Lovelace"]);
    }

    #[test]
    fn parses_test_profiles_as_argv_arrays() {
        let m = parse(
            "[test]\ndefault = \"regular\"\n\
             [test.profiles.regular]\nargs = [\"-x\", \"*::integration::*\"]\n",
        )
        .unwrap();
        assert_eq!(m.test.default.as_deref(), Some("regular"));
        assert_eq!(
            m.test.profiles["regular"].args,
            vec!["-x", "*::integration::*"]
        );
    }

    #[test]
    fn parses_test_incremental_facts() {
        let m = parse(
            "[test.incremental]\nassume_isolated_globals = true\n\
             ignore_effects = [\"Process\", \"Random\"]\nfuture = 1\n",
        )
        .unwrap();
        assert!(m.test.incremental.assume_isolated_globals);
        assert_eq!(m.test.incremental.ignore_effects, vec!["Process", "Random"]);
        assert!(
            unknown_field_warnings(&m)
                .iter()
                .any(|w| w.contains("`future` in [test.incremental]"))
        );
        let m = parse("[package]\nname = \"app\"\n").unwrap();
        assert!(!m.test.incremental.assume_isolated_globals);
        assert!(m.test.incremental.ignore_effects.is_empty());
    }

    #[test]
    fn rejects_profile_args_as_a_shell_string() {
        assert!(parse("[test.profiles.regular]\nargs = \"-x '*::integration::*'\"\n").is_err());
    }

    #[test]
    fn parsing_succeeds_with_unexpected_key() {
        // An unrecognized key must not fail deserialization: forward-compatible
        // manifests still load. The key is captured for a warning (see
        // `unknown_field_warnings`), never denied.
        let result = parse("[package]\nname = \"app\"\nfuture_feature = true\n");
        assert!(
            result.is_ok(),
            "manifest with an unexpected key should parse, got: {result:?}"
        );
    }

    #[test]
    fn captures_unknown_top_level_and_package_keys() {
        let m = parse("[package]\nname = \"a\"\nnmae = \"typo\"\n[wat]\nx = 1\n").unwrap();
        let warns = unknown_field_warnings(&m);
        assert!(warns.iter().any(|w| w.contains("nmae")), "got: {warns:?}");
        assert!(warns.iter().any(|w| w.contains("wat")), "got: {warns:?}");
    }

    #[test]
    fn toolchain_key_is_known_and_not_warned() {
        // `[toolchain]` is consumed by the `baml` wrapper, not this binary, so
        // it lands in `unknown` — but it's a legitimate key, not a typo, and
        // must not produce a warning. This mirrors a real manifest: a
        // `[toolchain]` table sitting alongside `[package]`. A genuine
        // top-level typo (`nmae`, before any table header) still warns.
        let m = parse(
            "nmae = \"typo\"\n\n[package]\nname = \"a\"\n\n[toolchain]\nchannel = \"nightly\"\n",
        )
        .unwrap();
        let warns = unknown_field_warnings(&m);
        assert!(
            !warns.iter().any(|w| w.contains("toolchain")),
            "toolchain must not warn, got: {warns:?}"
        );
        assert!(warns.iter().any(|w| w.contains("nmae")), "got: {warns:?}");
    }

    #[test]
    fn parses_bridge_section_with_spans_and_coexists_with_telemetry() {
        let m = parse(
            "[package]\nname = \"a\"\n\
             [bridge]\n\
             on_initial_telemetry_failure = \"warn\"\n\
             [bridge.build]\n\
             embed_telemetry_env = \"staging\"\n\
             [bridge.env_var_names]\n\
             BAML_TELEMETRY = \"MY_TELEMETRY\"\n\
             [bridge.lang_python]\n\
             language = \"python/pydantic\"\n\
             naming_convention = \"preserve-case\"\n\
             destination = \"../python\"\n\
             sdk_import_path = \"example.com/project/baml_sdk\"\n\
             package_name = \"my_app._generated\"\n\
             [bridge.worker]\n\
             recipe = \"cloudflare-workers\"\n\
             destination = \"./worker\"\n",
        )
        .unwrap();
        assert_eq!(m.bridge.len(), 2);
        assert!(unknown_field_warnings(&m).is_empty());
        let g = &m.bridge["lang_python"];
        assert_eq!(
            g.get_ref().package_name.as_ref().unwrap().get_ref(),
            "my_app._generated"
        );
        assert!(g.get_ref().unknown.is_empty());
        assert_eq!(
            g.get_ref().language.as_ref().unwrap().get_ref(),
            "python/pydantic"
        );
        assert!(
            g.get_ref().language.as_ref().unwrap().span().end
                > g.get_ref().language.as_ref().unwrap().span().start
        );
        assert_eq!(g.get_ref().destination.as_deref(), Some("../python"));
        assert_eq!(
            g.get_ref().sdk_import_path.as_ref().unwrap().get_ref(),
            "example.com/project/baml_sdk"
        );
        let w = &m.bridge["worker"];
        assert_eq!(
            w.get_ref().recipe.as_ref().unwrap().get_ref(),
            "cloudflare-workers"
        );
        assert_eq!(w.get_ref().destination.as_deref(), Some("./worker"));
    }

    #[test]
    fn project_manifests_allow_dependencies_and_reject_prelude() {
        let path = std::path::Path::new("baml.toml");
        let ok = parse("[package]\nname = \"app\"\n").unwrap();
        assert_eq!(reject_stdlib_only_tables(&ok, path), Ok(()));
        let deps =
            parse("[package]\nname = \"app\"\n[dependencies]\nutil = { path = \"../util\" }\n")
                .unwrap();
        assert_eq!(reject_stdlib_only_tables(&deps, path), Ok(()));
        let prelude = parse("[package]\nname = \"app\"\nprelude = true\n").unwrap();
        assert_eq!(
            reject_stdlib_only_tables(&prelude, path),
            Err(ManifestError::PreludeUnsupported {
                path: path.to_path_buf()
            })
        );
    }

    #[test]
    fn package_name_requires_table_and_name() {
        let path = std::path::Path::new("baml.toml");
        assert!(
            package_name(&parse("[scripts]\n").unwrap(), path)
                .unwrap_err()
                .to_string()
                .contains("[package]")
        );
        assert!(
            package_name(&parse("[package]\n").unwrap(), path)
                .unwrap_err()
                .to_string()
                .contains("name")
        );
        assert!(
            package_name(&parse("[package]\nname = \"\"\n").unwrap(), path)
                .unwrap_err()
                .to_string()
                .contains("cannot be empty")
        );
    }

    #[test]
    fn parses_zero_go_union_threshold_with_a_value_span() {
        let manifest = parse(
            "[bridge.go]\nlanguage = \"go\"\nnaming_convention = \"language\"\nmax_typed_union_arity = 0\n",
        )
        .unwrap();
        let threshold = manifest.bridge["go"]
            .get_ref()
            .max_typed_union_arity
            .as_ref()
            .unwrap();
        assert_eq!(*threshold.get_ref(), 0);
        assert!(threshold.span().end > threshold.span().start);
    }
}
