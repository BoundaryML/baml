//! Typed deserialization of a package's manifest, `baml.toml`, and of the
//! file that marks the top of a workspace, `baml.workspace.toml`.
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
#[derive(Debug, Default, Deserialize)]
pub struct BamlToml {
    /// `[package]`. Optional at the type level so the lenient
    /// introspection / `[scripts]` paths can parse a manifest that hasn't
    /// declared a package; the strict loader still requires it (see
    /// [`read_package`](crate::workspace::read_package)).
    pub package: Option<Package>,

    /// `[dependencies]` — the packages this package reaches, keyed by the
    /// name it spells them with. Cargo's shape: the key is the edge name.
    #[serde(default)]
    pub dependencies: IndexMap<String, DependencySpec>,

    /// `[scripts]` — cargo-style aliases for `baml run`.
    #[serde(default)]
    pub scripts: IndexMap<String, Script>,

    /// `[bridge.<name>]` subtables. The table key is the bridge name.
    #[serde(default)]
    pub bridge: IndexMap<String, Spanned<BridgeManifest>>,

    /// `[test]` — saved `baml test` invocations.
    #[serde(default)]
    pub test: TestManifest,

    /// `[toolchain]` — BAML toolchain selector (version, channel, or binary path).
    #[serde(default)]
    pub toolchain: Option<ToolchainManifest>,

    /// `[rust]` — Rust build settings for standalone packages.
    #[serde(default)]
    pub rust: RustManifest,

    /// Stray top-level keys. Captured (not denied) so typos surface as
    /// warnings and forward-compatible manifests still load.
    #[serde(flatten)]
    pub unknown: IndexMap<String, toml::Value>,
}

/// The whole `baml.workspace.toml`. An empty one is valid.
#[derive(Debug, Default, Deserialize)]
pub struct WorkspaceToml {
    /// `[dependencies]` that packages opt into with `{ workspace = true }`.
    /// Paths start from the folder holding this file.
    #[serde(default)]
    pub dependencies: IndexMap<String, DependencySpec>,

    /// `[toolchain]` — BAML toolchain selector for the workspace.
    #[serde(default)]
    pub toolchain: Option<ToolchainManifest>,

    /// `[rust]` — Rust build settings for the workspace.
    #[serde(default)]
    pub rust: RustManifest,

    #[serde(flatten)]
    pub unknown: IndexMap<String, toml::Value>,
}

/// `[toolchain]` — BAML toolchain selector (`version`, `channel`, or `path`).
#[derive(Debug, Default, Clone, PartialEq, Deserialize)]
pub struct ToolchainManifest {
    pub version: Option<String>,
    pub channel: Option<String>,
    pub path: Option<String>,

    #[serde(flatten)]
    pub unknown: IndexMap<String, toml::Value>,
}

/// Cargo profile for compiling a project's Rust code (`[rust].profile`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RustProfile {
    /// Optimized release profile (default across `check --rust`, `test`, `run`, `build`).
    #[default]
    Release,
    /// Unoptimized debug profile (`dev` Cargo profile, with debug assertions and overflow checks).
    Dev,
}

impl RustProfile {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Release => "release",
            Self::Dev => "dev",
        }
    }
}

/// `[rust]` — Rust build settings for a workspace (`baml.workspace.toml`)
/// or standalone package (`baml.toml`).
#[derive(Debug, Default, Clone, PartialEq, Deserialize)]
pub struct RustManifest {
    /// Cargo profile used to compile Rust crates (`"release"` or `"dev"`).
    pub profile: Option<RustProfile>,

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
/// The CLI's cloud configuration reads `boundary`; `baml_exec` reads `build`;
/// `btel_settings` reads `telemetry`.
const KNOWN_UNHANDLED_TOP_LEVEL_KEYS: &[&str] = &["boundary", "build", "telemetry"];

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

/// One `[dependencies]` entry. The edge name is the table key.
///
/// It has exactly one of `path`, relative to the folder holding the manifest,
/// and `workspace = true`, which takes the entry of the same name from
/// `baml.workspace.toml`. [`crate::workspace`] checks that and finds the
/// package.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(expecting = "a table such as `{ path = \"../auth\" }`")]
pub struct DependencySpec {
    pub path: Option<String>,
    pub workspace: Option<bool>,

    #[serde(flatten)]
    pub unknown: IndexMap<String, toml::Value>,
}

/// `[bridge.<name>]` — client SDK bridge configuration. Values are kept as
/// spanned values here; validation (and the spans for any diagnostics) is
/// performed by `generate.rs`, so non-bridge tooling never needs to know
/// bridge rules.
#[derive(Debug, Deserialize)]
pub struct BridgeManifest {
    /// Target SDK language (e.g. `"python"`, `"python/pydantic"`,
    /// `"typescript/node"`, `"go"`, `"rust"`).
    pub language: Option<Spanned<String>>,

    /// Destination directory the bridge writes into, resolved relative to the
    /// project root. Defaults to the project root.
    #[serde(default)]
    pub destination: Option<String>,

    /// e.g. `"preserve-case"`, `"language"`.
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

    /// Runtime backend the generated SDK targets: `"bridge"` (default) or
    /// `"native"` (`baml build --shared`).
    pub backend: Option<Spanned<String>>,

    #[serde(flatten)]
    pub unknown: IndexMap<String, toml::Value>,
}

/// Parse `baml.toml` text into the typed manifest.
pub fn parse(content: &str) -> Result<BamlToml, toml::de::Error> {
    toml::from_str(content)
}

/// Parse `baml.workspace.toml` text.
pub fn parse_workspace(content: &str) -> Result<WorkspaceToml, toml::de::Error> {
    toml::from_str(content)
}

/// What a project's manifest may not have.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ManifestError {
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

/// What the manifest claims the package is (BEP-085): `[package]`'s name,
/// version, organization and registry, as written. A blank value claims
/// nothing, the same as an omitted one.
pub fn package_claim(manifest: &BamlToml) -> baml_base::PackageClaim {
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
        .map(|package| baml_base::PackageClaim {
            identity: baml_base::ClaimedIdentity {
                registry: stated(&package.registry),
                organization: stated(&package.organization),
                name: stated(&package.name),
            },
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
    warnings.extend(unknown_dependency_keys(&manifest.dependencies));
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
    if let Some(toolchain) = &manifest.toolchain {
        for key in toolchain.unknown.keys() {
            warnings.push(format!("ignoring unrecognized key `{key}` in [toolchain]"));
        }
    }
    for key in manifest.rust.unknown.keys() {
        warnings.push(format!("ignoring unrecognized key `{key}` in [rust]"));
    }
    warnings
}

/// The same for `baml.workspace.toml`.
pub fn unknown_workspace_field_warnings(workspace: &WorkspaceToml) -> Vec<String> {
    let mut warnings: Vec<String> = workspace
        .unknown
        .keys()
        .map(|key| format!("ignoring unrecognized top-level key `{key}` in baml.workspace.toml"))
        .chain(unknown_dependency_keys(&workspace.dependencies))
        .collect();
    if let Some(toolchain) = &workspace.toolchain {
        for key in toolchain.unknown.keys() {
            warnings.push(format!("ignoring unrecognized key `{key}` in [toolchain]"));
        }
    }
    for key in workspace.rust.unknown.keys() {
        warnings.push(format!("ignoring unrecognized key `{key}` in [rust]"));
    }
    warnings
}

fn unknown_dependency_keys(
    dependencies: &IndexMap<String, DependencySpec>,
) -> impl Iterator<Item = String> {
    dependencies.iter().flat_map(|(name, dependency)| {
        dependency
            .unknown
            .keys()
            .map(move |key| format!("ignoring unrecognized key `{key}` in [dependencies.{name}]"))
    })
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
    fn package_claim_reads_the_package_table() {
        let m = parse(
            "[package]\nname = \"app\"\nversion = \"1.2.0\"\norganization = \"acme\"\n\
             registry = \"https://packages.example.com\"\n",
        )
        .unwrap();
        assert!(unknown_field_warnings(&m).is_empty());
        assert_eq!(
            package_claim(&m),
            baml_base::PackageClaim {
                identity: baml_base::ClaimedIdentity {
                    registry: Some("https://packages.example.com".to_owned()),
                    organization: Some("acme".to_owned()),
                    name: Some("app".to_owned()),
                },
                version: Some("1.2.0".to_owned()),
            }
        );
        let blank = parse("[package]\nname = \"app\"\nversion = \" \"\n").unwrap();
        assert_eq!(package_claim(&blank).version, None);
        assert_eq!(
            package_claim(&parse("[scripts]\n").unwrap()),
            baml_base::PackageClaim::default()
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
        assert_eq!(m.dependencies["util"].path.as_deref(), Some("../util"));
    }

    #[test]
    fn parses_a_workspace_manifest() {
        assert!(parse_workspace("").unwrap().dependencies.is_empty());
        let w = parse_workspace(
            "wat = 1\n[toolchain]\nversion = \"1.0.0\"\n\
             [dependencies]\nauth = { path = \"packages/auth\", pth = \"x\" }\n",
        )
        .unwrap();
        assert_eq!(
            w.dependencies["auth"].path.as_deref(),
            Some("packages/auth")
        );
        assert_eq!(
            unknown_workspace_field_warnings(&w),
            [
                "ignoring unrecognized top-level key `wat` in baml.workspace.toml",
                "ignoring unrecognized key `pth` in [dependencies.auth]",
            ]
        );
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
        let m = parse(
            "nmae = \"typo\"\n\n[package]\nname = \"a\"\n\n[toolchain]\nchannel = \"nightly\"\n",
        )
        .unwrap();
        assert_eq!(
            m.toolchain.as_ref().and_then(|t| t.channel.as_deref()),
            Some("nightly")
        );
        let warns = unknown_field_warnings(&m);
        assert!(
            !warns.iter().any(|w| w.contains("toolchain")),
            "toolchain must not warn, got: {warns:?}"
        );
        assert!(warns.iter().any(|w| w.contains("nmae")), "got: {warns:?}");

        let typo = parse("[toolchain]\nchanel = \"nightly\"\n").unwrap();
        assert_eq!(
            unknown_field_warnings(&typo),
            ["ignoring unrecognized key `chanel` in [toolchain]"]
        );
    }

    #[test]
    fn parses_rust_profile_in_package_and_workspace_manifests() {
        let pkg = parse("[package]\nname = \"a\"\n[rust]\nprofile = \"dev\"\nextra = 1\n").unwrap();
        assert_eq!(pkg.rust.profile, Some(RustProfile::Dev));
        assert_eq!(
            unknown_field_warnings(&pkg),
            ["ignoring unrecognized key `extra` in [rust]"]
        );

        let ws = parse_workspace("[rust]\nprofile = \"release\"\nbad = true\n").unwrap();
        assert_eq!(ws.rust.profile, Some(RustProfile::Release));
        assert_eq!(
            unknown_workspace_field_warnings(&ws),
            ["ignoring unrecognized key `bad` in [rust]"]
        );

        assert!(parse("[rust]\nprofile = \"fast\"\n").is_err());
    }

    #[test]
    fn parses_bridge_section_with_spans_and_coexists_with_telemetry() {
        let m = parse(
            "[package]\nname = \"a\"\n\
             [telemetry.bridge]\n\
             on_initial_telemetry_failure = \"warn\"\n\
             embed_telemetry_env = \"staging\"\n\
             [telemetry.bridge.env_var_names]\n\
             BAML_TELEMETRY = \"MY_TELEMETRY\"\n\
             [build.gc]\n\
             growth = 2\n\
             [bridge.lang_python]\n\
             language = \"python/pydantic\"\n\
             naming_convention = \"preserve-case\"\n\
             destination = \"../python\"\n\
             sdk_import_path = \"example.com/project/baml_sdk\"\n\
             package_name = \"my_app._generated\"\n",
        )
        .unwrap();
        assert_eq!(m.bridge.len(), 1);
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
