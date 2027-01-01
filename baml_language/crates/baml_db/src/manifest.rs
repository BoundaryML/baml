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

#[derive(Debug, Default, Deserialize)]
pub struct BamlToml {
    /// `[package]`. Optional at the type level so the lenient
    /// introspection / `[scripts]` paths can parse a manifest that hasn't
    /// declared a package; the strict loader still requires it (see
    /// [`read_package`](crate::workspace::read_package)).
    pub package: Option<Package>,

    #[serde(default)]
    pub dependencies: IndexMap<String, DependencySpec>,

    #[serde(default)]
    pub scripts: IndexMap<String, Script>,

    #[serde(default)]
    pub bridge: IndexMap<String, Spanned<BridgeManifest>>,

    #[serde(default)]
    pub test: TestManifest,

    /// Stray top-level keys. Captured (not denied) so typos surface as
    /// warnings and forward-compatible manifests still load.
    #[serde(flatten)]
    pub unknown: IndexMap<String, toml::Value>,
}

#[derive(Debug, Default, Deserialize)]
pub struct WorkspaceToml {
    #[serde(default)]
    pub dependencies: IndexMap<String, DependencySpec>,

    #[serde(flatten)]
    pub unknown: IndexMap<String, toml::Value>,
}

/// Test profiles deliberately store argv rather than duplicating the test
/// command's option schema. They are parsed by clap at invocation time.
#[derive(Debug, Default, Deserialize)]
pub struct TestManifest {
    pub default: Option<String>,

    #[serde(default)]
    pub profiles: IndexMap<String, TestProfileManifest>,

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

/// Top-level keys owned outside the compiler's manifest model, preserved in
/// [`BamlToml::unknown`].
/// The wrapper reads `toolchain` to choose the executable; the CLI's cloud
/// configuration reads `boundary`; `baml_exec` reads `build`; `btel_settings`
/// reads `telemetry`.
const KNOWN_UNHANDLED_TOP_LEVEL_KEYS: &[&str] = &["toolchain", "boundary", "build", "telemetry"];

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

    pub version: Option<String>,

    pub organization: Option<String>,

    pub registry: Option<String>,

    #[serde(flatten)]
    pub unknown: IndexMap<String, toml::Value>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub enum Script {
    Line(String),
    Tokens(Vec<String>),
}

impl Script {
    pub fn tokens(&self) -> Vec<String> {
        match self {
            Script::Line(s) => s.split_whitespace().map(str::to_string).collect(),
            Script::Tokens(t) => t.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(expecting = "a table such as `{ path = \"../auth\" }`")]
pub struct DependencySpec {
    pub path: Option<String>,
    pub workspace: Option<bool>,

    #[serde(flatten)]
    pub unknown: IndexMap<String, toml::Value>,
}

/// `[bridge.<name>.export]` — third-party package visibility for a bridge.
#[derive(Debug, Default, Deserialize)]
pub struct BridgeExportManifest {
    /// Additional non-root packages (e.g. `["openai", "stripe"]`) whose reached
    /// types may be exported by this bridge (classes default to `fields = false`,
    /// methods exported iff tagged `@baml.bridge.Export`, enums exported normally).
    /// `"baml"` is always automatically appended. Defaults to empty (`[]`).
    #[serde(default)]
    pub export_packages: Vec<Spanned<String>>,

    #[serde(flatten)]
    pub unknown: IndexMap<String, toml::Value>,
}

/// `[bridge.<name>]` — client SDK bridge configuration. Values are kept as
/// spanned values here; validation (and the spans for any diagnostics) is
/// performed by `generate.rs`, so non-bridge tooling never needs to know
/// bridge rules.
#[derive(Debug, Deserialize)]
pub struct BridgeManifest {
    pub language: Option<Spanned<String>>,

    #[serde(default)]
    pub destination: Option<String>,

    pub naming_convention: Option<Spanned<String>>,

    /// Calling mode for generated functions and methods: `"async"` or `"sync"`.
    pub client_mode: Option<Spanned<String>>,

    /// Import path of the generated SDK root. Required only by Go because
    /// generated subpackages must import one another by module path.
    pub sdk_import_path: Option<Spanned<String>>,

    pub package_name: Option<Spanned<String>>,

    pub max_typed_union_arity: Option<Spanned<i64>>,

    pub export: Option<Spanned<BridgeExportManifest>>,

    #[serde(flatten)]
    pub unknown: IndexMap<String, toml::Value>,
}

pub fn parse(content: &str) -> Result<BamlToml, toml::de::Error> {
    toml::from_str(content)
}

pub fn parse_workspace(content: &str) -> Result<WorkspaceToml, toml::de::Error> {
    toml::from_str(content)
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ManifestError {
    #[error(
        "{path}: `[package].prelude` is reserved for the standard library's own manifests. Remove it."
    )]
    PreludeUnsupported { path: std::path::PathBuf },
}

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
    for (name, profile) in &manifest.test.profiles {
        for key in profile.unknown.keys() {
            warnings.push(format!(
                "ignoring unrecognized key `{key}` in [test.profiles.{name}]"
            ));
        }
    }
    warnings
}

pub fn unknown_workspace_field_warnings(workspace: &WorkspaceToml) -> Vec<String> {
    workspace
        .unknown
        .keys()
        // The wrapper reads `toolchain` to choose the executable.
        .filter(|key| *key != "toolchain")
        .map(|key| format!("ignoring unrecognized top-level key `{key}` in baml.workspace.toml"))
        .chain(unknown_dependency_keys(&workspace.dependencies))
        .collect()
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
    fn rejects_profile_args_as_a_shell_string() {
        assert!(parse("[test.profiles.regular]\nargs = \"-x '*::integration::*'\"\n").is_err());
    }

    #[test]
    fn parsing_succeeds_with_unexpected_key() {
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
             client_mode = \"async\"\n\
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
        assert_eq!(g.get_ref().client_mode.as_ref().unwrap().get_ref(), "async");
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
