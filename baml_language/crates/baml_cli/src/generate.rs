#![allow(clippy::print_stderr)]

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    str::FromStr,
};

use anyhow::{Context, Result, anyhow};
use baml_db::{
    FileId, ProjectDiagnostics, Span,
    baml_compiler_diagnostics::{Diagnostic, DiagnosticId, DiagnosticPhase, Severity, render},
    manifest::RESERVED_BRIDGE_KEYS,
};
use baml_sdkgen_types::{
    GeneratedOutputFile, Generator, NamingConvention, NamingSupport, OutputType, SkipWarning,
    write_generated_output,
};
use clap::{
    Args, Subcommand,
    builder::{PossibleValuesParser, TypedValueParser},
};
use text_size::{TextRange, TextSize};
use toml::Spanned;
use toml_edit::{DocumentMut, Item, Table, value};

use crate::{
    ExitCode,
    commands::release_version,
    native_build::NativeBuildProfile,
    output::{Command, CommandContext, Outcome},
    recipe::Recipe,
    reporter::Reporter,
};

mod package_name;

fn generated_status(name: &str, files: usize, renames: usize, output_dir: &Path) -> String {
    let label = if renames == 1 {
        "identifier rename"
    } else {
        "identifier renames"
    };
    format!(
        "{name} ({files} file(s), {renames} {label} → {})",
        output_dir.display()
    )
}

/// Build or manage client bridges and deployment recipes.
///
/// Configured bridges live in `[bridge.<name>]` sections of `baml.toml`.
/// Use `baml bridge add` to add a language bridge or recipe, and
/// `baml bridge build` to build all configured bridges (or an ad-hoc one).
#[derive(Args, Clone, Debug)]
#[command(after_long_help = "\
Examples:
  Build all configured bridges:
    baml bridge build

  Build an ad-hoc Python bridge:
    baml bridge build --language python --destination ../

  Add a Python bridge to baml.toml:
    baml bridge add --language python --destination ../

  Add a Cloudflare Workers recipe bridge:
    baml bridge add --recipe cloudflare-workers --destination ./worker")]
pub struct BridgeArgs {
    #[command(subcommand)]
    pub command: BridgeCommand,
}

#[derive(Subcommand, Clone, Debug)]
pub enum BridgeCommand {
    /// Build configured `[bridge.<name>]` entries from baml.toml, or an ad-hoc
    /// language/recipe bridge.
    #[command(after_long_help = "\
Examples:
  Build all configured bridges in the current package:
    baml bridge build

  Build an ad-hoc Python bridge:
    baml bridge build --language python --destination ../

  Build a Cloudflare Workers bundle:
    baml bridge build --recipe cloudflare-workers --destination ./worker")]
    Build(BridgeBuildArgs),

    /// Add a `[bridge.<name>]` section to baml.toml.
    #[command(after_long_help = "\
Examples:
  Add a Python bridge:
    baml bridge add --language python --destination ../

  Add a Go bridge:
    baml bridge add --language go --destination ../ --sdk-import-path example.com/app/baml_sdk

  Add a Cloudflare Workers recipe bridge:
    baml bridge add --recipe cloudflare-workers --destination ./worker")]
    Add(AddBridgeArgs),
}

#[derive(Args, Clone, Debug, Default)]
pub struct BridgeBuildArgs {
    #[command(flatten)]
    pub telemetry: crate::embed_telemetry::EmbedTelemetryArgs,

    #[command(flatten)]
    pub compiler: crate::commands::CompilerArgs,

    /// Local package name to build bridges for (defaults to the current `baml.toml` package).
    #[arg(
        short = 'p',
        long = "package",
        value_name = "PACKAGE",
        help_heading = "Bridge options"
    )]
    pub package: Option<String>,

    /// Build a single ad-hoc language bridge without reading `[bridge.*]` from `baml.toml`.
    #[arg(
        long,
        value_name = "LANGUAGE",
        value_parser = bridge_language_parser(),
        conflicts_with = "recipe",
        help_heading = "Bridge options"
    )]
    pub language: Option<OutputType>,

    /// Build a single ad-hoc recipe bridge without reading `[bridge.*]` from `baml.toml`.
    #[arg(
        long,
        value_enum,
        value_name = "RECIPE",
        hide_possible_values = true,
        conflicts_with = "language",
        help = "Build a single ad-hoc deployment recipe [possible values: cloudflare-workers]",
        help_heading = "Bridge options"
    )]
    pub recipe: Option<Recipe>,

    /// Destination directory to write bridge output into.
    ///
    /// Overrides `destination` (and `package_name` subdirectory) when building
    /// configured bridges, or sets the output directory for an ad-hoc build.
    #[arg(long, value_name = "PATH", help_heading = "Bridge options")]
    pub destination: Option<PathBuf>,

    /// Go module import path for an ad-hoc `--language go` bridge.
    #[arg(long, value_name = "IMPORT_PATH", help_heading = "Bridge options")]
    pub sdk_import_path: Option<String>,

    /// Export only these BAML functions in recipe bridges. Repeatable.
    #[arg(
        short = 'f',
        long = "function",
        value_name = "NAME",
        help_heading = "Bridge options"
    )]
    pub functions: Vec<String>,

    /// Target the native runtime (language bridges are currently no-op placeholders).
    #[arg(long, conflicts_with = "wasm", help_heading = "Build options")]
    pub native: bool,

    /// Target the WebAssembly runtime (language bridges are currently no-op placeholders).
    #[arg(long, conflicts_with = "native", help_heading = "Build options")]
    pub wasm: bool,

    /// Optimize linked `.wasm` output with `wasm-opt -Os` for WebAssembly recipes.
    #[arg(long, help_heading = "Build options")]
    pub wasm_opt: bool,

    /// List every symbol a bridge skips, including the standard library's,
    /// instead of summarizing those in one line.
    #[arg(long, help_heading = "Bridge options")]
    pub show_all_skips: bool,

    #[command(flatten)]
    pub native_flags: crate::pack_command::NativeBuildFlags,
}

#[derive(Args, Clone, Debug)]
pub struct AddBridgeArgs {
    /// Local package name to update (defaults to the current `baml.toml` package).
    #[arg(short = 'p', long = "package", value_name = "PACKAGE")]
    pub package: Option<String>,

    /// Target SDK language (e.g. `python`, `typescript`, `go`, `rust`).
    #[arg(
        long,
        value_name = "LANGUAGE",
        value_parser = bridge_language_parser(),
        conflicts_with = "recipe"
    )]
    pub language: Option<OutputType>,

    /// Named deployment recipe to add.
    #[arg(
        long,
        value_enum,
        value_name = "RECIPE",
        hide_possible_values = true,
        conflicts_with = "language",
        help = "Named deployment recipe to add [possible values: cloudflare-workers]"
    )]
    pub recipe: Option<Recipe>,

    /// Destination directory stored in `[bridge.<name>].destination`.
    #[arg(long, value_name = "PATH")]
    pub destination: Option<PathBuf>,

    /// Optional table name for `[bridge.<name>]`.
    #[arg(long, value_name = "NAME")]
    pub name: Option<String>,

    /// Go module import path for the generated baml_sdk package.
    #[arg(long, value_name = "IMPORT_PATH")]
    pub sdk_import_path: Option<String>,
}

/// A validated language SDK bridge resolved from `[bridge.<name>]` or CLI flags.
struct LanguageBridgeDef {
    name: String,
    output_type: OutputType,
    /// Resolved `destination` root (absolute): the directory the SDK is placed under.
    output_root: PathBuf,
    /// Resolved SDK directory (absolute): `output_root` joined with the
    /// directory `package_name` selects.
    output_dir: PathBuf,
    /// `package_name` when the bridge section sets it.
    package_name: Option<String>,
    /// Required `naming_convention` from the bridge section.
    naming_convention: NamingConvention,
    /// Required for Go so generated packages can import the SDK root and one
    /// another. Other bridges leave this unset.
    sdk_import_path: Option<String>,
    max_typed_union_arity: usize,
}

/// A validated recipe bridge resolved from `[bridge.<name>]` or CLI flags.
struct RecipeBridgeDef {
    name: String,
    recipe: Recipe,
    destination: PathBuf,
    functions: Vec<String>,
}

/// A validated `[bridge.<name>]` entry: either a language SDK bridge or a
/// deployment/runtime recipe.
enum BridgeDef {
    Language(LanguageBridgeDef),
    Recipe(RecipeBridgeDef),
}

impl Command for BridgeArgs {
    type Output = ();

    fn run(&self, cx: &CommandContext) -> Result<Outcome<()>> {
        match &self.command {
            BridgeCommand::Build(args) => args.run(cx),
            BridgeCommand::Add(args) => args.run(cx),
        }
    }
}

impl AddBridgeArgs {
    fn run(&self, cx: &CommandContext) -> Result<Outcome<()>> {
        if self.language.is_none() && self.recipe.is_none() {
            crate::usage_bail!(
                "pass either `--language <LANGUAGE>` or `--recipe <RECIPE>` to `baml bridge add`"
            );
        }

        let root = crate::project_load::find_project_root_from(cx.project_dir.as_deref())?
            .ok_or_else(|| {
                anyhow!("no BAML project found; run `baml init` before adding a bridge")
            })?;
        let toml_path = root.join("baml.toml");
        if !toml_path.is_file() {
            anyhow::bail!(
                "`{}` has no baml.toml; run `baml init` before adding a bridge",
                root.display()
            );
        }

        crate::recipe::validate_package_selector(self.package.as_deref(), &root)?;

        let content = std::fs::read_to_string(&toml_path)
            .with_context(|| format!("failed to read {}", toml_path.display()))?;
        let manifest = baml_db::manifest::parse(&content)
            .with_context(|| format!("failed to parse {}", toml_path.display()))?;
        baml_db::manifest::package_name(&manifest, &toml_path)?;
        baml_db::manifest::reject_stdlib_only_tables(&manifest, &toml_path)?;

        if let Some(name) = self.name.as_deref() {
            validate_bridge_name(name)?;
        }

        let (updated, name) = if let Some(recipe) = self.recipe {
            if self.sdk_import_path.is_some() {
                crate::usage_bail!("`--sdk-import-path` is only valid for the Go language bridge");
            }
            let destination = self
                .destination
                .as_ref()
                .map(|p| path_to_toml_string(p))
                .unwrap_or_else(|| recipe.default_destination().to_string());
            add_recipe_bridge_to_manifest(&content, recipe, &destination, self.name.as_deref())
                .with_context(|| format!("failed to update {}", toml_path.display()))?
        } else {
            let output_type = self.language.expect("checked above");
            let mut generator = Generator::from(output_type);
            if let Some(dest) = &self.destination {
                generator.output_dir = Some(path_to_toml_string(dest));
            }
            match (output_type, self.sdk_import_path.as_deref()) {
                (OutputType::Go, Some(import_path)) if is_valid_go_import_path(import_path) => {
                    generator.sdk_import_path = Some(import_path.to_string());
                }
                (OutputType::Go, Some(import_path)) => {
                    crate::usage_bail!("invalid Go SDK import path `{import_path}`");
                }
                (OutputType::Go, None) => {
                    crate::usage_bail!(
                        "the Go bridge requires `--sdk-import-path <MODULE>/baml_sdk`"
                    );
                }
                (_, Some(_)) => {
                    crate::usage_bail!("`--sdk-import-path` is only valid for the Go bridge");
                }
                (_, None) => {}
            }

            add_language_bridge_to_manifest(&content, &generator, self.name.as_deref())
                .with_context(|| format!("failed to update {}", toml_path.display()))?
        };

        std::fs::write(&toml_path, updated)
            .with_context(|| format!("failed to write {}", toml_path.display()))?;

        Reporter::new().finish("Added", format!("bridge.{name} to {}", toml_path.display()));
        Ok(Outcome::ok(()))
    }
}

fn path_to_toml_string(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn validate_bridge_name(name: &str) -> Result<()> {
    if name.trim().is_empty() {
        crate::usage_bail!("bridge name cannot be empty");
    }
    if RESERVED_BRIDGE_KEYS.contains(&name) {
        crate::usage_bail!(
            "bridge name `{name}` is reserved for `[bridge]` telemetry settings; choose another name"
        );
    }
    Ok(())
}

/// Short and canonical names accepted by `--language` and `[bridge.<name>].language`.
const LANGUAGE_ALIASES: &[(&str, OutputType)] = &[
    ("python", OutputType::PythonPydantic),
    ("typescript", OutputType::TypescriptNode),
    ("ts", OutputType::TypescriptNode),
];

fn all_language_names() -> Vec<&'static str> {
    let mut names: Vec<&'static str> = LANGUAGE_ALIASES.iter().map(|(alias, _)| *alias).collect();
    for &ot in OutputType::all() {
        let add = ot.add_name();
        if !names.contains(&add) {
            names.push(add);
        }
        let canon = match ot {
            OutputType::PythonPydantic => "python/pydantic",
            OutputType::PythonPydanticV1 => "python/pydantic/v1",
            OutputType::TypescriptNode => "typescript/node",
            OutputType::TypescriptWeb => "typescript/web",
            OutputType::Go => "go",
            OutputType::Rust => "rust",
            OutputType::Java => "java",
            OutputType::Swift => "swift",
            OutputType::Cpp => "cpp",
            OutputType::CSharp => "csharp",
        };
        if !names.contains(&canon) {
            names.push(canon);
        }
    }
    names
}

pub(crate) fn parse_bridge_language(value: &str) -> Result<OutputType, String> {
    if let Some((_, ot)) = LANGUAGE_ALIASES.iter().find(|(alias, _)| *alias == value) {
        return Ok(*ot);
    }
    if let Some(&ot) = OutputType::all().iter().find(|ot| value == ot.add_name()) {
        return Ok(ot);
    }
    value.parse::<OutputType>().map_err(|_| {
        let expected = all_language_names().join(", ");
        format!("unknown bridge language `{value}`; expected one of: {expected}")
    })
}

fn bridge_language_parser() -> impl TypedValueParser<Value = OutputType> {
    PossibleValuesParser::new(all_language_names())
        .map(|value| parse_bridge_language(&value).expect("possible bridge language must parse"))
}

fn ensure_bridge_table(document: &mut DocumentMut) -> Result<&mut Table> {
    if document.get("bridge").is_none() {
        let mut bridges = Table::new();
        bridges.set_implicit(true);
        document.insert("bridge", Item::Table(bridges));
    }
    document["bridge"]
        .as_table_mut()
        .context("`bridge` must be a TOML table")
}

fn next_free_bridge_name(
    manifest: &baml_db::manifest::BamlToml,
    prefix: &str,
    explicit: Option<&str>,
) -> Result<String> {
    if let Some(name) = explicit {
        if manifest.bridge.contains_key(name) {
            anyhow::bail!("[bridge.{name}] already exists in baml.toml");
        }
        return Ok(name.to_string());
    }
    if !manifest.bridge.contains_key(prefix) && prefix != "client" {
        return Ok(prefix.to_string());
    }
    Ok((1..)
        .map(|index| format!("{prefix}{index}"))
        .find(|name| !manifest.bridge.contains_key(name))
        .expect("bridge index space is unbounded"))
}

fn add_language_bridge_to_manifest(
    content: &str,
    generator: &Generator,
    explicit_name: Option<&str>,
) -> Result<(String, String)> {
    let manifest = baml_db::manifest::parse(content).context("invalid baml.toml")?;
    let name = next_free_bridge_name(&manifest, "client", explicit_name)?;

    let mut document = content
        .parse::<DocumentMut>()
        .context("invalid baml.toml")?;
    let bridges = ensure_bridge_table(&mut document)?;

    let mut table = Table::new();
    table.insert("language", value(generator.output_type.to_string()));
    if let Some(destination) = &generator.output_dir {
        table.insert("destination", value(destination));
    }
    table.insert(
        "naming_convention",
        value(generator.naming_convention.to_string()),
    );
    if let Some(sdk_import_path) = &generator.sdk_import_path {
        table.insert("sdk_import_path", value(sdk_import_path));
    }
    if let Some(max_typed_union_arity) = generator.max_typed_union_arity {
        let max_typed_union_arity = i64::try_from(max_typed_union_arity)
            .context("max_typed_union_arity exceeds TOML's integer range")?;
        table.insert("max_typed_union_arity", value(max_typed_union_arity));
    }
    bridges.insert(&name, Item::Table(table));

    Ok((document.to_string(), name))
}

fn add_recipe_bridge_to_manifest(
    content: &str,
    recipe: Recipe,
    destination: &str,
    explicit_name: Option<&str>,
) -> Result<(String, String)> {
    let manifest = baml_db::manifest::parse(content).context("invalid baml.toml")?;
    let name = next_free_bridge_name(&manifest, recipe.default_bridge_name(), explicit_name)?;

    let mut document = content
        .parse::<DocumentMut>()
        .context("invalid baml.toml")?;
    let bridges = ensure_bridge_table(&mut document)?;

    let mut table = Table::new();
    table.insert("recipe", value(recipe.as_str()));
    table.insert("destination", value(destination));
    bridges.insert(&name, Item::Table(table));

    Ok((document.to_string(), name))
}

impl BridgeBuildArgs {
    fn run(&self, cx: &CommandContext) -> Result<Outcome<()>> {
        let failed = || Ok(Outcome::new((), ExitCode::Failure));
        let reporter = Reporter::new();
        reporter.status(
            "Building",
            format!("bridges with CLI version: {}", release_version()),
        );

        let session = crate::project_session::ProjectSession::open(cx.project_dir.as_deref())?;
        if session.is_empty() {
            crate::reporter::print_error(format_args!(
                "no .baml files found in {}",
                session.root().display()
            ));
            return failed();
        }
        session.prime();
        let (mut db, package, from) = (session.db, session.package, session.resolved.root);
        let from = from
            .canonicalize()
            .with_context(|| format!("failed to resolve project root {}", from.display()))?;

        crate::recipe::validate_package_selector(self.package.as_deref(), &from)?;

        let source_files = package.files(&db).clone();
        let diagnostics = baml_db::collect_diagnostics(&db);
        let errors: Vec<_> = diagnostics
            .iter()
            .filter(|d| d.severity == Severity::Error)
            .collect();
        if !errors.is_empty() {
            let rendered = crate::check_command::render_project_diagnostics(
                &db,
                &errors.iter().copied().cloned().collect::<Vec<_>>(),
            );
            eprintln!("{rendered}");
            return failed();
        }

        let bridges = if let Some(output_type) = self.language {
            vec![BridgeDef::Language(
                self.ad_hoc_language_bridge(output_type, &from)?,
            )]
        } else if let Some(recipe) = self.recipe {
            vec![BridgeDef::Recipe(self.ad_hoc_recipe_bridge(recipe, &from)?)]
        } else {
            reporter.spin("Resolving", "[bridge] sections in baml.toml");
            let (discovered, bridge_diags) = discover_bridges(&from);
            if !bridge_diags.is_empty() {
                let mut sources = HashMap::new();
                let mut file_paths = HashMap::new();
                for sf in &source_files {
                    let file_id = sf.file_id(&db);
                    sources.insert(file_id, sf.text(&db).to_string());
                    file_paths.insert(file_id, sf.path(&db));
                }
                let toml_path = from.join("baml.toml");
                if let Ok(content) = std::fs::read_to_string(&toml_path) {
                    sources.insert(manifest_file_id(), content);
                    file_paths.insert(manifest_file_id(), toml_path);
                }
                let rendered = render::render_diagnostics(
                    &bridge_diags,
                    &sources,
                    &file_paths,
                    &crate::output::diagnostic_render_config(),
                );
                eprintln!("{rendered}");
                return failed();
            }
            if discovered.is_empty() {
                crate::reporter::print_error("no `[bridge.<name>]` sections found in baml.toml");
                #[allow(clippy::print_stderr)]
                {
                    eprintln!();
                    eprintln!("add a bridge section to `baml.toml`, for example:");
                    eprintln!();
                    eprintln!("  [bridge.my_client]");
                    eprintln!("  language = \"python/pydantic\"");
                    eprintln!("  destination = \"../python\"");
                    eprintln!("  naming_convention = \"preserve-case\"");
                    eprintln!();
                    eprintln!("or add a Cloudflare Workers recipe:");
                    eprintln!();
                    eprintln!(
                        "  baml bridge add --recipe cloudflare-workers --destination ./worker"
                    );
                }
                return failed();
            }
            discovered
        };

        let mut language_bridges = Vec::new();
        let mut recipe_bridges = Vec::new();
        for b in bridges {
            match b {
                BridgeDef::Language(l) => language_bridges.push(l),
                BridgeDef::Recipe(r) => recipe_bridges.push(r),
            }
        }

        let wasm_enabled = self.wasm || !recipe_bridges.is_empty();
        self.native_flags.validate(self.native || wasm_enabled)?;
        if self.wasm_opt && !wasm_enabled {
            crate::usage_bail!(
                "`--wasm-opt` can only be used with `--wasm` or a WebAssembly recipe."
            );
        }
        if self.native && !recipe_bridges.is_empty() {
            crate::usage_bail!(
                "`--native` cannot be used with WebAssembly recipes such as `cloudflare-workers`."
            );
        }
        if self.telemetry.embed_telemetry && language_bridges.is_empty() {
            crate::usage_bail!("`--embed-telemetry` is not supported for WebAssembly recipes yet.");
        }

        let mut total_files = 0usize;
        let mut skipped_duds = 0usize;

        // 1. Build recipe bridges (e.g. `cloudflare-workers`).
        if !recipe_bridges.is_empty() {
            let project_name = crate::project_load::resolve_project_name(Some(&from))?;
            db.exclude_tests(package);
            let linked = {
                let diags = ProjectDiagnostics::collect(&db);
                let world = crate::check_command::checked_world(
                    &diags,
                    package,
                    "cannot build bridge recipe: compilation errors found",
                )?;
                world
                    .compile_linked_mir(crate::project_session::CLI_OPT_LEVEL)
                    .map_err(|e| anyhow!("compilation failed: {e}"))?
            };

            for recipe_bridge in &recipe_bridges {
                let dest = resolve_override_destination(
                    self.destination.as_deref(),
                    &recipe_bridge.destination,
                )?;
                let effective_fns: &[String] = if !self.functions.is_empty() {
                    &self.functions
                } else {
                    &recipe_bridge.functions
                };
                let roots = crate::recipe::collect_recipe_roots(&linked, None, effective_fns)?;
                match recipe_bridge.recipe {
                    Recipe::CloudflareWorkers => {
                        reporter.spin(
                            "Building",
                            format!("{} ({})", recipe_bridge.name, recipe_bridge.recipe),
                        );
                        match crate::recipe::build_cloudflare_workers_recipe(
                            &db,
                            package,
                            &linked,
                            &roots,
                            &dest,
                            &project_name,
                            None,
                            NativeBuildProfile::Release,
                            self.wasm_opt,
                            &self.native_flags,
                            &reporter,
                        )? {
                            crate::recipe::RecipeBuildOutcome::Built {
                                dest_dir,
                                written_files,
                                ..
                            } => {
                                let count = written_files.len();
                                reporter.status(
                                    "Built",
                                    format!(
                                        "{} ({}, {} file(s) → {})",
                                        recipe_bridge.name,
                                        recipe_bridge.recipe,
                                        count,
                                        dest_dir.display()
                                    ),
                                );
                                total_files += count;
                            }
                            crate::recipe::RecipeBuildOutcome::Scaffolded => {
                                return Ok(Outcome::new((), ExitCode::Usage));
                            }
                        }
                    }
                }
            }
        }

        // 2. Build language bridges.
        if !language_bridges.is_empty() {
            if self.native || self.wasm {
                let target_label = if self.native { "native" } else { "wasm" };
                for bridge in &language_bridges {
                    reporter.status(
                        "Skipped",
                        format!(
                            "{} ({} bridge for {target_label} target is not implemented yet)",
                            bridge.name, bridge.output_type
                        ),
                    );
                    skipped_duds += 1;
                }
            } else {
                total_files += self.build_vm_language_bridges(
                    &mut db,
                    package,
                    &from,
                    &source_files,
                    &language_bridges,
                    &reporter,
                )?;
            }
        }

        if total_files == 0 && skipped_duds == 0 {
            crate::reporter::print_error("no files generated (no supported bridges found)");
            return failed();
        }

        if total_files > 0 {
            reporter.finish("Finished", format!("generated {total_files} file(s)"));
        } else {
            reporter.finish(
                "Finished",
                format!(
                    "{skipped_duds} language bridge(s) skipped (not yet implemented for target)"
                ),
            );
        }
        Ok(Outcome::ok(()))
    }

    fn ad_hoc_language_bridge(
        &self,
        output_type: OutputType,
        project_root: &Path,
    ) -> Result<LanguageBridgeDef> {
        let sdk_import_path = match (output_type, self.sdk_import_path.as_deref()) {
            (OutputType::Go, Some(import_path)) if is_valid_go_import_path(import_path) => {
                Some(import_path.to_string())
            }
            (OutputType::Go, Some(import_path)) => {
                crate::usage_bail!("invalid Go SDK import path `{import_path}`");
            }
            (OutputType::Go, None) => {
                crate::usage_bail!("the Go bridge requires `--sdk-import-path <MODULE>/baml_sdk`");
            }
            (_, Some(_)) => {
                crate::usage_bail!("`--sdk-import-path` is only valid for the Go bridge");
            }
            (_, None) => None,
        };
        let generator = Generator::from(output_type);
        let output_root = match &self.destination {
            Some(dest) if dest.is_absolute() => dest.clone(),
            Some(dest) => std::env::current_dir()
                .context("failed to resolve current directory for bridge destination")?
                .join(dest),
            None => project_root.to_path_buf(),
        };
        let output_dir = output_root.join(package_name::relative_directory(output_type, None));
        Ok(LanguageBridgeDef {
            name: output_type.to_string(),
            output_type,
            output_root,
            output_dir,
            package_name: None,
            naming_convention: generator.naming_convention,
            sdk_import_path,
            max_typed_union_arity: sdkgen_go::DEFAULT_MAX_TYPED_UNION_ARITY,
        })
    }

    fn ad_hoc_recipe_bridge(&self, recipe: Recipe, project_root: &Path) -> Result<RecipeBridgeDef> {
        if self.sdk_import_path.is_some() {
            crate::usage_bail!("`--sdk-import-path` is only valid for the Go language bridge");
        }
        let destination = match &self.destination {
            Some(dest) if dest.is_absolute() => dest.clone(),
            Some(dest) => std::env::current_dir()
                .context("failed to resolve current directory for bridge destination")?
                .join(dest),
            None => project_root.join(recipe.default_destination()),
        };
        Ok(RecipeBridgeDef {
            name: recipe.default_bridge_name().to_string(),
            recipe,
            destination,
            functions: self.functions.clone(),
        })
    }

    fn build_vm_language_bridges(
        &self,
        db: &mut baml_db::ProjectDatabase,
        package: baml_db::SourceRoot,
        from: &Path,
        source_files: &[baml_db::SourceFile],
        generators: &[LanguageBridgeDef],
        reporter: &Reporter,
    ) -> Result<usize> {
        let mut embedded_baml_toml = build_embedded_baml_toml(from)?;
        let mut manifest: toml::Value = toml::from_str(&embedded_baml_toml)?;
        let mut telemetry: btel_settings::artifact::ArtifactTelemetry =
            manifest["__baml_codegen"]["telemetry"].clone().try_into()?;
        self.telemetry.apply(
            &mut telemetry,
            &manifest,
            btel_settings::artifact::ArtifactKind::Bridge,
        )?;

        db.exclude_tests(package);
        baml_db::prime_file_indexes_parallel(db);

        let pool = baml_ide::build_symbol_pool(db, package);

        reporter.spin("Compiling", format!("{} file(s)", source_files.len()));
        let mut program = db
            .get_bytecode(package)
            .map_err(|e| anyhow!("compilation failed: {e}"))?;
        crate::build_record::register(
            db,
            package,
            &mut program,
            btel_types::BuildOrigin::Generate,
            &telemetry,
            from,
        );
        let baml_bytecode = baml_artifact::encode(baml_artifact::ArtifactKind::Program, &program)
            .map_err(|e| anyhow!("failed to serialize BAML bytecode: {e}"))?;
        if self.telemetry.embed_telemetry {
            manifest["__baml_codegen"]["telemetry"] = toml::Value::try_from(telemetry)?;
            let original = std::fs::read_to_string(from.join("baml.toml"))?;
            let owned = toml::Table::from_iter([(
                "__baml_codegen".to_owned(),
                manifest["__baml_codegen"].clone(),
            )]);
            embedded_baml_toml = format!("{original}\n{}", toml::to_string(&owned)?);
        }
        let source_root = baml_db::project_source_root(from);
        let user_baml_files = source_files
            .iter()
            .map(|source_file| {
                let path = source_file.path(db);
                let relative_path = path.strip_prefix(&source_root).with_context(|| {
                    format!(
                        "BAML source {} is outside {}",
                        path.display(),
                        source_root.display()
                    )
                })?;
                Ok((
                    relative_path.to_path_buf(),
                    source_file.text(db).to_string(),
                ))
            })
            .collect::<Result<Vec<_>>>()?;

        let mut total_files = 0;

        let destinations = generators
            .iter()
            .map(|generator| {
                if self.language.is_some() {
                    Ok(generator.output_dir.clone())
                } else {
                    resolve_override_destination(self.destination.as_deref(), &generator.output_dir)
                }
            })
            .collect::<Result<Vec<PathBuf>>>()?;

        for (generator, output_dir) in generators.iter().zip(&destinations) {
            if generator.package_name.is_some() {
                package_name::ensure_claimable(&generator.name, output_dir)?;
            }
        }

        for (generator, output_dir) in generators.iter().zip(destinations.iter().cloned()) {
            reporter.spin("Generating", &generator.name);

            if generator.output_type == OutputType::CSharp {
                let report = sdkgen_csharp::generate_into(sdkgen_csharp::CSharpGenerateRequest {
                    symbols: &pool,
                    program_bytes: &baml_bytecode,
                    embedded_baml_toml: &embedded_baml_toml,
                    cli_version: release_version(),
                    required_bridge_version: baml_version::CANONICAL_VERSION,
                    program_identity: &generator.name,
                    output_directory: output_dir.clone(),
                })?;
                let count = report.written_files.len();
                reporter.status(
                    "Generated",
                    generated_status(&generator.name, count, 0, &output_dir),
                );
                total_files += count;
                continue;
            }

            let mut identifier_renames = Vec::new();
            let generated: Vec<(PathBuf, Vec<u8>)> = match generator.output_type {
                OutputType::PythonPydantic | OutputType::PythonPydanticV1 => {
                    let generated =
                        sdkgen_python_pydantic2::generate_with_bytecode_and_metadata_and_source_files(
                            &pool,
                            &baml_bytecode,
                            &embedded_baml_toml,
                            &user_baml_files,
                            generator.naming_convention,
                        );
                    identifier_renames = generated.renames;
                    generated
                        .files
                        .into_iter()
                        .map(|(path, content)| (path, content.into_bytes()))
                        .collect()
                }
                OutputType::TypescriptNode => {
                    sdkgen_typescript_shared::sdkgen_typescript::to_source_code_with_bytecode_and_metadata(
                        &pool,
                        &baml_bytecode,
                        &embedded_baml_toml,
                        generator.naming_convention,
                    )
                    .into_iter()
                    .map(|(path, content)| (path, content.into_bytes()))
                    .collect()
                }
                OutputType::TypescriptWeb => {
                    sdkgen_typescript_shared::sdkgen_typescript_web::to_source_code_with_bytecode_and_metadata(
                        &pool,
                        &baml_bytecode,
                        &embedded_baml_toml,
                        generator.naming_convention,
                    )
                    .into_iter()
                    .map(|(path, content)| (path, content.into_bytes()))
                    .collect()
                }
                OutputType::Rust => {
                    let crate_name = generator
                        .package_name
                        .as_deref()
                        .unwrap_or(sdkgen_rust::DEFAULT_LIB_NAME);
                    let generated = sdkgen_rust::to_source_code_with_bytecode_and_metadata(
                        &pool,
                        &baml_bytecode,
                        &embedded_baml_toml,
                        &sdkgen_rust::RustGenOptions {
                            naming_convention: generator.naming_convention,
                            package_name: crate_name.to_string(),
                            lib_name: crate_name.to_string(),
                            runtime_dep: format!("\"={}\"", baml_version::CANONICAL_VERSION),
                            manifest_extra: None,
                            edition: "2024".to_string(),
                        },
                    );
                    report_skipped(reporter, "Rust", &generated.warnings, self.show_all_skips);
                    generated
                        .files
                        .into_iter()
                        .map(|(path, content)| (path, content.into_bytes()))
                        .collect()
                }
                OutputType::Go => {
                    let generated =
                        sdkgen_go::try_to_source_code_with_bytecode_and_metadata_and_options(
                            &pool,
                            &baml_bytecode,
                            &embedded_baml_toml,
                            &sdkgen_go::GoGenOptions {
                                naming_convention: generator.naming_convention,
                                sdk_import_path: generator
                                    .sdk_import_path
                                    .as_deref()
                                    .expect("validated Go bridge must have sdk_import_path"),
                                package_name: generator
                                    .package_name
                                    .as_deref()
                                    .unwrap_or(sdkgen_go::DEFAULT_PACKAGE_NAME),
                                max_typed_union_arity: generator.max_typed_union_arity,
                            },
                        )
                        .map_err(|error| anyhow!("failed to generate Go SDK: {error}"))?;
                    report_skipped(reporter, "Go", &generated.warnings, self.show_all_skips);
                    generated
                        .files
                        .into_iter()
                        .map(|(path, content)| (path, content.into_bytes()))
                        .collect()
                }
                OutputType::Cpp => {
                    let source_paths: Vec<PathBuf> = source_files
                        .iter()
                        .map(|sf| {
                            let path = sf.path(db);
                            path.strip_prefix(from).unwrap_or(&path).to_path_buf()
                        })
                        .collect();
                    sdkgen_cpp::to_source_code_with_bytecode_and_metadata(
                        &pool,
                        &source_paths,
                        &baml_bytecode,
                        &embedded_baml_toml,
                    )
                    .into_iter()
                    .map(|(path, content)| (path, content.into_bytes()))
                    .collect()
                }
                OutputType::Java => sdkgen_java::to_source_code_with_bytecode_and_metadata(
                    &pool,
                    &baml_bytecode,
                    &embedded_baml_toml,
                    generator.naming_convention,
                )
                .into_iter()
                .map(|(path, content)| (path, content.into_bytes()))
                .collect(),
                OutputType::Swift => sdkgen_swift::to_source_code_with_bytecode_and_metadata(
                    &pool,
                    &baml_bytecode,
                    &embedded_baml_toml,
                    generator.naming_convention,
                )
                .into_iter()
                .map(|(path, content)| (path, content.into_bytes()))
                .collect(),
                OutputType::CSharp => unreachable!("C# generation commits atomically above"),
            };

            let output = generated
                .into_iter()
                .map(|(path, contents)| GeneratedOutputFile::new(path, contents))
                .collect();
            let report = write_generated_output(&output_dir, output).with_context(|| {
                format!(
                    "failed to install generated output in {}",
                    output_dir.display()
                )
            })?;
            let count = report.written_files.len();
            reporter.status(
                "Generated",
                generated_status(
                    &generator.name,
                    count,
                    identifier_renames.len(),
                    &output_dir,
                ),
            );
            for rename in &identifier_renames {
                reporter.status(
                    "Renamed",
                    format!(
                        "{} `{}`: `{}` → `{}` ({})",
                        rename.kind, rename.fqn, rename.original, rename.generated, rename.reason,
                    ),
                );
            }
            if self.destination.is_none()
                && generator.package_name.is_some()
                && let Some(previous) =
                    package_name::superseded_default_output(&generator.output_root, &destinations)
            {
                reporter.warning(format!(
                    "bridge `{}` now writes to {}; the earlier output in {} is no longer \
                     updated and can be deleted",
                    generator.name,
                    output_dir.display(),
                    previous.display()
                ));
            }
            total_files += count;
        }

        Ok(total_files)
    }
}

fn resolve_override_destination(requested: Option<&Path>, default: &Path) -> Result<PathBuf> {
    Ok(match requested {
        Some(requested) if requested.is_absolute() => requested.to_path_buf(),
        Some(requested) => std::env::current_dir()
            .context("failed to resolve the current directory for bridge output")?
            .join(requested),
        None => default.to_path_buf(),
    })
}

fn report_skipped(reporter: &Reporter, sdk: &str, warnings: &[SkipWarning], show_all: bool) {
    let mut dependency_skips = 0;
    for warning in warnings {
        if warning.local || show_all {
            reporter.warning(format!("skipped `{}`: {}", warning.fqn, warning.reason));
        } else {
            dependency_skips += 1;
        }
    }
    if dependency_skips > 0 {
        reporter.warning(format!(
            "skipped {dependency_skips} standard-library and dependency symbol(s) the {sdk} bridge cannot represent yet (run with --show-all-skips to list them)"
        ));
    }
}

fn build_embedded_baml_toml(project_root: &Path) -> Result<String> {
    let path = project_root.join("baml.toml");
    let content = std::fs::read_to_string(&path)
        .with_context(|| format!("failed to read {}", path.display()))?;
    let document = content
        .parse::<DocumentMut>()
        .with_context(|| format!("failed to parse {}", path.display()))?;
    if document.contains_key("__baml_codegen") {
        anyhow::bail!(
            "{} uses reserved table `[__baml_codegen]`; remove it because `baml bridge build` owns generated-bytecode metadata.",
            path.display()
        );
    }

    let mut embedded = content;
    if !embedded.ends_with('\n') {
        embedded.push('\n');
    }
    let manifest: toml::Value = toml::from_str(&embedded)?;
    let telemetry = btel_settings::artifact::ArtifactTelemetry::from_manifest(
        &manifest,
        btel_settings::artifact::ArtifactKind::Bridge,
    )?;
    let metadata = toml::Table::from_iter([
        ("metadata_version".to_owned(), toml::Value::Integer(1)),
        (
            "toolchain".to_owned(),
            toml::Value::Table(toml::Table::from_iter([(
                "version".to_owned(),
                toml::Value::String(baml_version::CANONICAL_VERSION.to_owned()),
            )])),
        ),
        ("telemetry".to_owned(), toml::Value::try_from(telemetry)?),
    ]);
    let owned =
        toml::Table::from_iter([("__baml_codegen".to_owned(), toml::Value::Table(metadata))]);
    embedded.push('\n');
    embedded.push_str(&toml::to_string(&owned)?);
    Ok(embedded)
}

fn manifest_file_id() -> FileId {
    FileId::new(0x0FFF_FFFF)
}

/// Read `baml.toml`'s `[bridge.<name>]` sections and run per-target validation.
fn discover_bridges(root: &Path) -> (Vec<BridgeDef>, Vec<Diagnostic>) {
    let mut bridges = Vec::new();
    let mut diags = Vec::new();

    let Ok(content) = std::fs::read_to_string(root.join("baml.toml")) else {
        return (bridges, diags);
    };
    let Ok(manifest) = baml_db::manifest::parse(&content) else {
        return (bridges, diags);
    };

    for (name, spanned) in &manifest.bridge {
        let table_range = to_text_range(spanned.span());
        let entry = spanned.get_ref();

        if entry.language.is_some() && entry.recipe.is_some() {
            diags.push(
                Diagnostic::error(
                    DiagnosticId::InvalidGeneratorPropertyValue,
                    format!("bridge `{name}` cannot set both `language` and `recipe`; pick one"),
                )
                .with_primary(
                    Span {
                        file_id: manifest_file_id(),
                        range: table_range,
                    },
                    "both `language` and `recipe` are set",
                )
                .with_phase(DiagnosticPhase::Validation),
            );
            continue;
        }

        if let Some(recipe_val) = entry.recipe.as_ref() {
            match recipe_val.get_ref().parse::<Recipe>() {
                Ok(recipe) => {
                    let destination = root.join(
                        entry
                            .destination
                            .as_deref()
                            .unwrap_or_else(|| recipe.default_destination()),
                    );
                    let functions = entry
                        .functions
                        .iter()
                        .map(|f| f.get_ref().clone())
                        .collect();
                    bridges.push(BridgeDef::Recipe(RecipeBridgeDef {
                        name: name.clone(),
                        recipe,
                        destination,
                        functions,
                    }));
                }
                Err(msg) => {
                    diags.push(
                        Diagnostic::error(
                            DiagnosticId::InvalidGeneratorPropertyValue,
                            format!("bridge `{name}`: {msg}"),
                        )
                        .with_primary(
                            Span {
                                file_id: manifest_file_id(),
                                range: to_text_range(recipe_val.span()),
                            },
                            "unknown recipe",
                        )
                        .with_phase(DiagnosticPhase::Validation),
                    );
                }
            }
            continue;
        }

        let output_type =
            parse_required_language(name, entry.language.as_ref(), table_range, &mut diags);
        let naming_convention = parse_required_property::<NamingConvention>(
            name,
            "naming_convention",
            entry.naming_convention.as_ref(),
            r#""preserve-case" or "language""#,
            table_range,
            &mut diags,
        );
        let sdk_import_path = if matches!(output_type, Some(OutputType::Go)) {
            parse_required_go_import_path(
                name,
                entry.sdk_import_path.as_ref(),
                table_range,
                &mut diags,
            )
        } else {
            None
        };
        let max_typed_union_arity = if matches!(output_type, Some(OutputType::Go)) {
            match entry.max_typed_union_arity.as_ref() {
                None => sdkgen_go::DEFAULT_MAX_TYPED_UNION_ARITY,
                Some(value) if *value.get_ref() >= 0 => *value.get_ref() as usize,
                Some(value) => {
                    diags.push(
                        Diagnostic::error(
                            DiagnosticId::InvalidGeneratorPropertyValue,
                            format!(
                                "Go bridge `{name}` requires `max_typed_union_arity` to be zero or greater"
                            ),
                        )
                        .with_primary(
                            Span {
                                file_id: manifest_file_id(),
                                range: to_text_range(value.span()),
                            },
                            "negative union threshold",
                        )
                        .with_phase(DiagnosticPhase::Validation),
                    );
                    sdkgen_go::DEFAULT_MAX_TYPED_UNION_ARITY
                }
            }
        } else {
            if let Some(value) = entry.max_typed_union_arity.as_ref() {
                diags.push(
                    Diagnostic::error(
                        DiagnosticId::InvalidGeneratorPropertyValue,
                        format!(
                            "bridge `{name}` sets Go-only property `max_typed_union_arity` on a non-Go target"
                        ),
                    )
                    .with_primary(
                        Span {
                            file_id: manifest_file_id(),
                            range: to_text_range(value.span()),
                        },
                        "remove this Go-only property",
                    )
                    .with_phase(DiagnosticPhase::Validation),
                );
            }
            sdkgen_go::DEFAULT_MAX_TYPED_UNION_ARITY
        };
        let package_name = match (output_type, entry.package_name.as_ref()) {
            (Some(output_type), Some(value)) => {
                parse_package_name(name, output_type, value, &mut diags)
            }
            (_, None) => Ok(None),
            (None, Some(_)) => Err(()),
        };

        let (Some(output_type), Some(naming_convention), Ok(package_name)) =
            (output_type, naming_convention, package_name)
        else {
            continue;
        };
        let output_root = root.join(entry.destination.as_deref().unwrap_or("."));
        let output_dir = output_root.join(package_name::relative_directory(
            output_type,
            package_name.as_deref(),
        ));
        if let NamingSupport::Only(required_naming_convention) = output_type.naming_support()
            && naming_convention != required_naming_convention
        {
            let range = entry
                .naming_convention
                .as_ref()
                .map(|value| to_text_range(value.span()))
                .unwrap_or(table_range);
            diags.push(
                Diagnostic::error(
                    DiagnosticId::InvalidGeneratorPropertyValue,
                    format!(
                        "bridge `{name}` with `language = \"{output_type}\"` requires `naming_convention = \"{required_naming_convention}\"`"
                    ),
                )
                .with_primary(
                    Span {
                        file_id: manifest_file_id(),
                        range,
                    },
                    format!("use `{required_naming_convention}` for `{output_type}`"),
                )
                .with_phase(DiagnosticPhase::Validation),
            );
            continue;
        }
        if output_type == OutputType::Go && sdk_import_path.is_none() {
            continue;
        }
        if let (Some(import_path), Some(package_name), Some(value)) = (
            sdk_import_path.as_deref(),
            package_name.as_deref(),
            entry.sdk_import_path.as_ref(),
        ) && !go_import_path_names_package(import_path, package_name)
        {
            let expected = match import_path.rsplit_once('/') {
                Some((prefix, _)) => format!("{prefix}/{package_name}"),
                None => format!("example.com/{package_name}"),
            };
            diags.push(
                Diagnostic::error(
                    DiagnosticId::InvalidGeneratorPropertyValue,
                    format!(
                        "Go bridge `{name}` sets `package_name = \"{package_name}\"`, so \
                         the last segment of `sdk_import_path` must be `{package_name}`, e.g. \
                         `{expected}`"
                    ),
                )
                .with_primary(
                    Span {
                        file_id: manifest_file_id(),
                        range: to_text_range(value.span()),
                    },
                    format!("expected `{expected}`"),
                )
                .with_phase(DiagnosticPhase::Validation),
            );
            continue;
        }

        bridges.push(BridgeDef::Language(LanguageBridgeDef {
            name: name.clone(),
            output_type,
            output_root,
            output_dir,
            package_name,
            naming_convention,
            sdk_import_path,
            max_typed_union_arity,
        }));
    }

    (bridges, diags)
}

fn parse_required_language(
    bridge_name: &str,
    value: Option<&Spanned<String>>,
    table_range: TextRange,
    diags: &mut Vec<Diagnostic>,
) -> Option<OutputType> {
    let expected = r#"one of: "python", "python/pydantic", "python/pydantic/v1", "typescript", "typescript/node", "typescript/web", "swift", "go", "rust", "java", "cpp", "csharp" (or `recipe = "cloudflare-workers"`)"#;
    let Some(value) = value else {
        diags.push(
            Diagnostic::error(
                DiagnosticId::MissingGeneratorProperty,
                format!(
                    "bridge `{bridge_name}` is missing required property `language` or `recipe` (expected {expected})"
                ),
            )
            .with_primary(
                Span {
                    file_id: manifest_file_id(),
                    range: table_range,
                },
                "missing `language` or `recipe`",
            )
            .with_phase(DiagnosticPhase::Validation),
        );
        return None;
    };

    match parse_bridge_language(value.get_ref()) {
        Ok(parsed) => Some(parsed),
        Err(_) => {
            diags.push(
                Diagnostic::error(
                    DiagnosticId::InvalidGeneratorPropertyValue,
                    format!(
                        "invalid value `{}` for `language` on bridge `{bridge_name}` (expected {expected})",
                        value.get_ref()
                    ),
                )
                .with_primary(
                    Span {
                        file_id: manifest_file_id(),
                        range: to_text_range(value.span()),
                    },
                    "invalid value",
                )
                .with_phase(DiagnosticPhase::Validation),
            );
            None
        }
    }
}

fn parse_package_name(
    bridge_name: &str,
    output_type: OutputType,
    value: &Spanned<String>,
    diags: &mut Vec<Diagnostic>,
) -> Result<Option<String>, ()> {
    let package_name = value.get_ref();
    let (message, label) = match package_name::validate(output_type, package_name) {
        Ok(()) => return Ok(Some(package_name.clone())),
        Err(package_name::PackageNameError::Unsupported) => (
            format!("`package_name` is not supported for language `{output_type}` yet"),
            format!("remove `package_name` from bridge `{bridge_name}`"),
        ),
        Err(package_name::PackageNameError::Invalid(expected)) => (
            format!("invalid `package_name` `{package_name}` on bridge `{bridge_name}`"),
            expected.to_string(),
        ),
    };
    diags.push(
        Diagnostic::error(DiagnosticId::InvalidGeneratorPropertyValue, message)
            .with_primary(
                Span {
                    file_id: manifest_file_id(),
                    range: to_text_range(value.span()),
                },
                label,
            )
            .with_phase(DiagnosticPhase::Validation),
    );
    Err(())
}

fn parse_required_go_import_path(
    bridge_name: &str,
    value: Option<&Spanned<String>>,
    table_range: TextRange,
    diags: &mut Vec<Diagnostic>,
) -> Option<String> {
    let Some(value) = value else {
        diags.push(
            Diagnostic::error(
                DiagnosticId::MissingGeneratorProperty,
                format!(
                    "Go bridge `{bridge_name}` is missing required property \
                     `sdk_import_path` (for example `example.com/project/baml_sdk`)"
                ),
            )
            .with_primary(
                Span {
                    file_id: manifest_file_id(),
                    range: table_range,
                },
                "missing Go SDK import path",
            )
            .with_phase(DiagnosticPhase::Validation),
        );
        return None;
    };

    let import_path = value.get_ref();
    let valid = is_valid_go_import_path(import_path);
    if valid {
        return Some(import_path.clone());
    }

    diags.push(
        Diagnostic::error(
            DiagnosticId::InvalidGeneratorPropertyValue,
            format!("invalid `sdk_import_path` `{import_path}` on Go bridge `{bridge_name}`"),
        )
        .with_primary(
            Span {
                file_id: manifest_file_id(),
                range: to_text_range(value.span()),
            },
            "expected slash-delimited non-empty segments without whitespace, backslashes, `.` or `..`",
        )
        .with_phase(DiagnosticPhase::Validation),
    );
    None
}

fn go_import_path_names_package(import_path: &str, package_name: &str) -> bool {
    import_path.rsplit('/').next() == Some(package_name)
}

fn is_valid_go_import_path(import_path: &str) -> bool {
    !import_path.is_empty()
        && !import_path.chars().any(char::is_whitespace)
        && !import_path.contains('\\')
        && import_path
            .split('/')
            .all(|segment| !segment.is_empty() && segment != "." && segment != "..")
}

fn parse_required_property<T: FromStr>(
    bridge_name: &str,
    property: &str,
    value: Option<&Spanned<String>>,
    expected: &str,
    table_range: TextRange,
    diags: &mut Vec<Diagnostic>,
) -> Option<T> {
    let Some(value) = value else {
        diags.push(
            Diagnostic::error(
                DiagnosticId::MissingGeneratorProperty,
                format!(
                    "bridge `{bridge_name}` is missing required property \
                     `{property}` (expected {expected})"
                ),
            )
            .with_primary(
                Span {
                    file_id: manifest_file_id(),
                    range: table_range,
                },
                "missing required property",
            )
            .with_phase(DiagnosticPhase::Validation),
        );
        return None;
    };

    match value.get_ref().parse::<T>() {
        Ok(parsed) => Some(parsed),
        Err(_) => {
            diags.push(
                Diagnostic::error(
                    DiagnosticId::InvalidGeneratorPropertyValue,
                    format!(
                        "invalid value `{}` for `{property}` on bridge \
                         `{bridge_name}` (expected {expected})",
                        value.get_ref()
                    ),
                )
                .with_primary(
                    Span {
                        file_id: manifest_file_id(),
                        range: to_text_range(value.span()),
                    },
                    "invalid value",
                )
                .with_phase(DiagnosticPhase::Validation),
            );
            None
        }
    }
}

fn to_text_range(span: std::ops::Range<usize>) -> TextRange {
    TextRange::new(
        TextSize::new(span.start as u32),
        TextSize::new(span.end as u32),
    )
}

#[cfg(test)]
mod tests {
    use std::{
        fs,
        path::{Path, PathBuf},
    };

    use super::{
        AddBridgeArgs, BridgeBuildArgs, BridgeDef, Diagnostic, Generator, LanguageBridgeDef,
        NamingConvention, NamingSupport, OutputType, Recipe, add_language_bridge_to_manifest,
        add_recipe_bridge_to_manifest, build_embedded_baml_toml, discover_bridges,
        generated_status, is_valid_go_import_path, parse_bridge_language,
    };
    use crate::output::CommandContext;

    fn language_bridges(bridges: Vec<BridgeDef>) -> Vec<LanguageBridgeDef> {
        bridges
            .into_iter()
            .filter_map(|b| match b {
                BridgeDef::Language(l) => Some(l),
                BridgeDef::Recipe(_) => None,
            })
            .collect()
    }

    /// Test blocks and checkout paths must not affect persisted production bytecode.
    #[test]
    fn generation_bytecode_is_unchanged_by_test_blocks() {
        let directory = tempfile::tempdir().unwrap();
        let production = r#"
function Halve(n: int) -> int {
    let outer = (x: int) -> int {
        let inner = (y: int) -> int { y / 2 }
        inner(x)
    };
    outer(n)
}

function Recover() -> string {
    (throw "production throw") catch (e) {
        _ => "production recovery"
    }
}
"#;
        let tests = r#"
test "ONLY_TEST_5246_inline" { assert.equal(Halve(4), 2) }

testset "ONLY_TEST_5246_suite" {
    let setup = "ONLY_TEST_5246_setup";
    test "leaf" { assert.equal(setup, "ONLY_TEST_5246_setup") }
    testset "nested" {
        test "deep" {
            let outer = () -> int {
                let inner = () -> int { Halve(8) };
                inner()
            };
            let caught = (throw "ONLY_TEST_5246_throw") catch (e) {
                _ => outer()
            };
            assert.equal(caught, 4);
        }
    }
}
"#;
        let mut bytecodes = Vec::new();
        for (name, extra) in [("project1", ""), ("project2", tests)] {
            let project = directory.path().join(name);
            fs::create_dir_all(project.join("baml_src")).unwrap();
            fs::write(
                project.join("baml_src/file1.baml"),
                format!("{production}{extra}"),
            )
            .unwrap();
            fs::write(
                project.join("baml.toml"),
                r#"[package]
name = "generate_without_tests"
[bridge.rust]
language = "rust"
destination = "generated"
naming_convention = "preserve-case"
"#,
            )
            .unwrap();

            let result = BridgeBuildArgs::default()
                .run(&CommandContext::for_test(Some(&project)))
                .unwrap();
            assert!(matches!(result.status, crate::ExitCode::Success));
            bytecodes
                .push(fs::read(project.join("generated/baml_sdk/src/_inlinedbaml.bin")).unwrap());
        }
        assert!(
            bytecodes[0] == bytecodes[1],
            "test/testset blocks or checkout paths changed the generated bytecode"
        );
    }

    #[test]
    fn generated_status_counts_files_and_renames() {
        assert_eq!(
            generated_status("py", 4, 1, Path::new("generated")),
            "py (4 file(s), 1 identifier rename → generated)"
        );
    }

    fn go_manifest(threshold: Option<i64>) -> String {
        let threshold = threshold
            .map(|value| format!("max_typed_union_arity = {value}\n"))
            .unwrap_or_default();
        format!(
            "[package]\nname = \"test\"\n\n[bridge.go]\nlanguage = \"go\"\nnaming_convention = \"language\"\nsdk_import_path = \"example.com/test/baml_sdk\"\n{threshold}"
        )
    }

    fn discover_with_manifest(content: &str) -> (Vec<LanguageBridgeDef>, Vec<Diagnostic>) {
        let directory = tempfile::tempdir().unwrap();
        fs::write(directory.path().join("baml.toml"), content).unwrap();
        let (bridges, diags) = discover_bridges(directory.path());
        (language_bridges(bridges), diags)
    }

    #[test]
    fn bridge_output_directories_use_the_shared_convention() {
        let directory = tempfile::tempdir().unwrap();
        fs::write(
            directory.path().join("baml.toml"),
            "[package]\nname = \"test\"\n\n[bridge.csharp_default]\nlanguage = \"csharp\"\nnaming_convention = \"language\"\n\n[bridge.csharp_explicit]\nlanguage = \"csharp\"\ndestination = \"generated\"\nnaming_convention = \"language\"\n\n[bridge.python]\nlanguage = \"python/pydantic\"\nnaming_convention = \"preserve-case\"\n",
        )
        .unwrap();

        let (bridges, diagnostics) = discover_bridges(directory.path());
        let generators = language_bridges(bridges);

        assert!(diagnostics.is_empty(), "{diagnostics:?}");
        let output_for = |name: &str| {
            &generators
                .iter()
                .find(|generator| generator.name == name)
                .unwrap()
                .output_dir
        };
        assert_eq!(
            output_for("csharp_default"),
            &directory.path().join("baml_sdk")
        );
        assert_eq!(
            output_for("csharp_explicit"),
            &directory.path().join("generated").join("baml_sdk")
        );
        assert_eq!(output_for("python"), &directory.path().join("baml_sdk"));
    }

    fn python_manifest(package_name: &str) -> String {
        format!(
            "[package]\nname = \"test\"\n\n[bridge.py]\nlanguage = \"python/pydantic\"\nnaming_convention = \"language\"\ndestination = \"out\"\npackage_name = \"{package_name}\"\n"
        )
    }

    #[test]
    fn python_package_name_nests_the_sdk_under_destination() {
        let directory = tempfile::tempdir().unwrap();
        fs::write(
            directory.path().join("baml.toml"),
            python_manifest("alien_sdk._generated"),
        )
        .unwrap();

        let (bridges, diagnostics) = discover_bridges(directory.path());
        let generators = language_bridges(bridges);

        assert!(diagnostics.is_empty(), "{diagnostics:?}");
        assert_eq!(
            generators[0].package_name.as_deref(),
            Some("alien_sdk._generated")
        );
        assert_eq!(generators[0].output_root, directory.path().join("out"));
        assert_eq!(
            generators[0].output_dir,
            directory.path().join("out/alien_sdk/_generated")
        );
    }

    #[test]
    fn invalid_python_package_names_are_rejected_at_their_value() {
        for (package_name, expected) in [
            ("alien-sdk", "dotted Python import path"),
            ("alien_sdk.class", "dotted Python import path"),
            ("alien_sdk..x", "dotted Python import path"),
            ("", "dotted Python import path"),
            ("baml_bridge.sdk", "BAML Python runtime"),
        ] {
            let manifest = python_manifest(package_name);
            let (generators, diagnostics) = discover_with_manifest(&manifest);
            assert!(generators.is_empty(), "{package_name}");
            assert_eq!(diagnostics.len(), 1, "{package_name}: {diagnostics:?}");
            let diagnostic = &diagnostics[0];
            assert_eq!(
                diagnostic.id,
                baml_db::baml_compiler_diagnostics::DiagnosticId::InvalidGeneratorPropertyValue
            );
            assert_eq!(
                diagnostic.message,
                format!("invalid `package_name` `{package_name}` on bridge `py`")
            );
            assert!(
                format!("{diagnostic:?}").contains(expected),
                "{package_name}: {diagnostic:?}"
            );
            let value = format!("\"{package_name}\"");
            let start = manifest.find(&value).unwrap();
            assert_eq!(
                diagnostic.primary_span().unwrap().range,
                super::to_text_range(start..start + value.len())
            );
        }
    }

    #[test]
    fn package_name_is_rejected_on_targets_that_cannot_rename_their_sdk() {
        for output_type in [
            OutputType::Swift,
            OutputType::Java,
            OutputType::Cpp,
            OutputType::CSharp,
        ] {
            let naming_convention = output_type.naming_support().default_convention();
            let (generators, diagnostics) = discover_with_manifest(&format!(
                "[package]\nname = \"test\"\n\n[bridge.client]\nlanguage = \"{output_type}\"\nnaming_convention = \"{naming_convention}\"\npackage_name = \"my_sdk\"\n"
            ));
            assert!(generators.is_empty(), "{output_type}");
            assert_eq!(diagnostics.len(), 1, "{output_type}: {diagnostics:?}");
            assert_eq!(
                diagnostics[0].message,
                format!("`package_name` is not supported for language `{output_type}` yet")
            );
        }
    }

    fn manifest_with_package_name(output_type: OutputType, extra: &str) -> String {
        let naming_convention = output_type.naming_support().default_convention();
        format!(
            "[package]\nname = \"test\"\n\n[bridge.client]\nlanguage = \"{output_type}\"\nnaming_convention = \"{naming_convention}\"\ndestination = \"out\"\npackage_name = \"alien_api\"\n{extra}"
        )
    }

    #[test]
    fn go_rust_and_typescript_package_names_name_the_sdk_directory() {
        for (output_type, extra) in [
            (
                OutputType::Go,
                "sdk_import_path = \"example.com/test/alien_api\"\n",
            ),
            (OutputType::Rust, ""),
            (OutputType::TypescriptNode, ""),
            (OutputType::TypescriptWeb, ""),
        ] {
            let directory = tempfile::tempdir().unwrap();
            fs::write(
                directory.path().join("baml.toml"),
                manifest_with_package_name(output_type, extra),
            )
            .unwrap();

            let (bridges, diagnostics) = discover_bridges(directory.path());
            let generators = language_bridges(bridges);

            assert!(diagnostics.is_empty(), "{output_type}: {diagnostics:?}");
            assert_eq!(
                generators[0].output_dir,
                directory.path().join("out/alien_api"),
                "{output_type}"
            );
        }
    }

    #[test]
    fn go_import_path_must_end_in_the_configured_package_name() {
        let manifest = manifest_with_package_name(
            OutputType::Go,
            "sdk_import_path = \"example.com/test/baml_sdk\"\n",
        );
        let (generators, diagnostics) = discover_with_manifest(&manifest);

        assert!(generators.is_empty());
        assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
        assert_eq!(
            diagnostics[0].message,
            "Go bridge `client` sets `package_name = \"alien_api\"`, so the last segment of `sdk_import_path` must be `alien_api`, e.g. `example.com/test/alien_api`"
        );
        let value = "\"example.com/test/baml_sdk\"";
        let start = manifest.find(value).unwrap();
        assert_eq!(
            diagnostics[0].primary_span().unwrap().range,
            super::to_text_range(start..start + value.len())
        );

        let (generators, diagnostics) = discover_with_manifest(
            &go_manifest(None).replace("example.com/test/baml_sdk", "example.com/test/client"),
        );
        assert!(diagnostics.is_empty(), "{diagnostics:?}");
        assert_eq!(generators.len(), 1);
    }

    #[test]
    fn go_import_path_compares_whole_segments() {
        assert!(super::go_import_path_names_package(
            "alien_api",
            "alien_api"
        ));
        assert!(super::go_import_path_names_package(
            "example.com/test/alien_api",
            "alien_api"
        ));
        assert!(!super::go_import_path_names_package(
            "example.com/test/my_alien_api",
            "alien_api"
        ));
        assert!(!super::go_import_path_names_package(
            "my_alien_api",
            "alien_api"
        ));
    }

    #[test]
    fn invalid_go_rust_and_typescript_package_names_are_rejected() {
        for (output_type, package_name, extra) in [
            (
                OutputType::Go,
                "Alien",
                "sdk_import_path = \"example.com/test/Alien\"\n",
            ),
            (OutputType::Rust, "baml_bridge", ""),
            (OutputType::TypescriptNode, "a/b", ""),
        ] {
            let manifest = manifest_with_package_name(output_type, extra)
                .replace("\"alien_api\"", &format!("\"{package_name}\""));
            let (generators, diagnostics) = discover_with_manifest(&manifest);
            assert!(generators.is_empty(), "{output_type}");
            assert_eq!(diagnostics.len(), 1, "{output_type}: {diagnostics:?}");
            assert_eq!(
                diagnostics[0].message,
                format!("invalid `package_name` `{package_name}` on bridge `client`")
            );
        }
    }

    fn build_bridges_for_project(project: &std::path::Path) -> anyhow::Result<crate::ExitCode> {
        BridgeBuildArgs::default()
            .run(&CommandContext::for_test(Some(project)))
            .map(|outcome| outcome.status)
    }

    fn python_project(package_name: &str) -> tempfile::TempDir {
        let project = tempfile::tempdir().unwrap();
        fs::create_dir_all(project.path().join("baml_src")).unwrap();
        fs::write(
            project.path().join("baml_src/main.baml"),
            "class Person {\n  name string\n}\n\nfunction Echo(p: Person) -> Person {\n  p\n}\n",
        )
        .unwrap();
        fs::write(
            project.path().join("baml.toml"),
            python_manifest(package_name),
        )
        .unwrap();
        project
    }

    fn python_files(directory: &std::path::Path) -> Vec<std::path::PathBuf> {
        let mut files = Vec::new();
        let mut pending = vec![directory.to_path_buf()];
        while let Some(next) = pending.pop() {
            for entry in fs::read_dir(next).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    pending.push(path);
                } else if path
                    .extension()
                    .is_some_and(|extension| extension == "py" || extension == "pyi")
                {
                    files.push(path.strip_prefix(directory).unwrap().to_path_buf());
                }
            }
        }
        files
    }

    #[test]
    fn python_sdk_generates_into_a_nested_package_without_naming_it() {
        let project = python_project("pkg.sub");

        let result = build_bridges_for_project(project.path()).unwrap();

        assert!(matches!(result, crate::ExitCode::Success));
        let out = project.path().join("out");
        let sdk = out.join("pkg/sub");
        assert!(sdk.join("__init__.py").is_file());
        assert!(sdk.join("_typemap.py").is_file());
        assert!(!out.join("pkg/__init__.py").exists());
        assert!(!out.join("pkg/.gitignore").exists());
        assert!(!out.join("baml_sdk").exists());
        let files = python_files(&sdk);
        assert!(files.len() > 10, "{files:?}");
        for file in files {
            let content = fs::read_to_string(sdk.join(&file)).unwrap();
            assert!(
                !content.contains("baml_sdk"),
                "{} names `baml_sdk`",
                file.display()
            );
        }
    }

    #[test]
    fn describe_topics_match_the_generated_call_forms() {
        let project = python_project("unused");
        fs::write(
            project.path().join("baml_src/main.baml"),
            "class Ticket {\n  title string\n}\n\nfunction ClassifyTicket(text: string) -> Ticket {\n  Ticket { title: text }\n}\n",
        )
        .unwrap();
        fs::write(
            project.path().join("baml.toml"),
            "[package]\nname = \"test\"\n\n\
             [bridge.py]\nlanguage = \"python/pydantic\"\nnaming_convention = \"language\"\ndestination = \"py\"\n\n\
             [bridge.ts]\nlanguage = \"typescript/node\"\nnaming_convention = \"preserve-case\"\ndestination = \"ts\"\n",
        )
        .unwrap();

        let result = build_bridges_for_project(project.path()).unwrap();

        assert!(matches!(result, crate::ExitCode::Success));
        for (topic, sdk_file, async_decl, sync_decl, name) in [
            (
                "python",
                "py/baml_sdk/__init__.pyi",
                "\nasync def classify_ticket(",
                "\ndef classify_ticket_sync(",
                "classify_ticket",
            ),
            (
                "typescript",
                "ts/baml_sdk/index.ts",
                "\nexport const ClassifyTicket = defineFunction(\"user.ClassifyTicket\", \"async\"",
                "\nexport const ClassifyTicket_sync = defineFunction(\"user.ClassifyTicket\", \"sync\"",
                "ClassifyTicket",
            ),
        ] {
            let sdk = fs::read_to_string(project.path().join(sdk_file)).unwrap();
            assert!(sdk.contains(async_decl), "{sdk_file}: {sdk}");
            assert!(sdk.contains(sync_decl), "{sdk_file}: {sdk}");
            let mut text = Vec::new();
            crate::describe_command::write_keyword(
                &mut text,
                &crate::paint::Painter::new(false, false),
                topic,
            )
            .unwrap();
            let text = String::from_utf8(text).unwrap();
            let calls = text.matches(&format!("{name}(")).count();
            assert!(calls > 0, "{topic}: {text}");
            assert_eq!(
                text.matches(&format!("await {name}(")).count(),
                calls,
                "`baml describe {topic}` calls the async `{name}` without `await`:\n{text}"
            );
            if topic == "python" {
                assert!(text.contains(&format!("{name}_sync(")), "{topic}: {text}");
            }
        }
    }

    #[test]
    fn named_rust_go_and_typescript_sdks_carry_their_name() {
        let project = python_project("unused");
        fs::write(
            project.path().join("baml.toml"),
            "[package]\nname = \"test\"\n\n\
             [bridge.rs]\nlanguage = \"rust\"\nnaming_convention = \"language\"\ndestination = \"rust\"\npackage_name = \"alien_api\"\n\n\
             [bridge.go]\nlanguage = \"go\"\nnaming_convention = \"language\"\ndestination = \"go\"\npackage_name = \"alien_api\"\nsdk_import_path = \"example.com/test/alien_api\"\n\n\
             [bridge.ts]\nlanguage = \"typescript/node\"\nnaming_convention = \"preserve-case\"\ndestination = \"ts\"\npackage_name = \"alien-api\"\n",
        )
        .unwrap();

        let result = build_bridges_for_project(project.path()).unwrap();

        assert!(matches!(result, crate::ExitCode::Success));
        let manifest =
            fs::read_to_string(project.path().join("rust/alien_api/Cargo.toml")).unwrap();
        assert!(
            manifest.contains("[package]\nname = \"alien_api\"\n"),
            "{manifest}"
        );
        assert!(
            manifest.contains("[lib]\nname = \"alien_api\"\n"),
            "{manifest}"
        );
        let invocation =
            fs::read_to_string(project.path().join("go/alien_api/invocation.go")).unwrap();
        assert!(invocation.contains("\npackage alien_api\n"), "{invocation}");
        assert!(project.path().join("ts/alien-api/index.ts").is_file());
        for default in ["rust", "go", "ts"] {
            assert!(!project.path().join(default).join("baml_sdk").exists());
        }
    }

    #[test]
    fn named_python_sdk_refuses_a_directory_of_hand_written_files() {
        let project = python_project("alien_sdk");
        let package = project.path().join("out/alien_sdk");
        fs::create_dir_all(&package).unwrap();
        fs::write(package.join("__init__.py"), "# hand-written\n").unwrap();

        let error = build_bridges_for_project(project.path())
            .unwrap_err()
            .to_string();

        assert!(error.contains("refusing to generate `py` into"), "{error}");
        assert!(error.contains("alien_sdk"), "{error}");
        assert_eq!(
            fs::read_to_string(package.join("__init__.py")).unwrap(),
            "# hand-written\n"
        );
        assert!(!package.join(".gitignore").exists());
    }

    #[test]
    fn named_python_sdk_generates_into_a_fresh_clone_of_its_committed_gitignore() {
        let project = python_project("alien_sdk._generated");
        let package = project.path().join("out/alien_sdk/_generated");
        fs::create_dir_all(&package).unwrap();
        fs::write(
            package.join(".gitignore"),
            baml_sdkgen_types::GENERATED_GITIGNORE,
        )
        .unwrap();

        let result = build_bridges_for_project(project.path()).unwrap();

        assert!(matches!(result, crate::ExitCode::Success));
        assert!(package.join("__init__.py").is_file());
    }

    #[test]
    fn a_refused_named_sdk_stops_the_run_before_any_bridge_writes() {
        let project = python_project("unused");
        fs::write(
            project.path().join("baml.toml"),
            "[package]\nname = \"test\"\n\n\
             [bridge.a]\nlanguage = \"python/pydantic\"\nnaming_convention = \"language\"\ndestination = \"out\"\npackage_name = \"first_sdk\"\n\n\
             [bridge.b]\nlanguage = \"python/pydantic\"\nnaming_convention = \"language\"\ndestination = \"out\"\npackage_name = \"alien_sdk\"\n",
        )
        .unwrap();
        let package = project.path().join("out/alien_sdk");
        fs::create_dir_all(&package).unwrap();
        fs::write(package.join("__init__.py"), "# hand-written\n").unwrap();

        let error = build_bridges_for_project(project.path())
            .unwrap_err()
            .to_string();

        assert!(error.contains("refusing to generate `b` into"), "{error}");
        assert!(!project.path().join("out/first_sdk").exists());
    }

    #[test]
    fn named_python_sdk_refuses_hand_written_files_under_a_destination_override() {
        let project = python_project("alien_sdk._generated");
        let package = project.path().join("elsewhere/alien_sdk");
        fs::create_dir_all(&package).unwrap();
        fs::write(package.join("__init__.py"), "# hand-written\n").unwrap();

        let error = BridgeBuildArgs {
            destination: Some(package.clone()),
            ..Default::default()
        }
        .run(&CommandContext::for_test(Some(project.path())))
        .unwrap_err()
        .to_string();

        assert!(error.contains("refusing to generate `py` into"), "{error}");
        assert_eq!(
            fs::read_to_string(package.join("__init__.py")).unwrap(),
            "# hand-written\n"
        );
        assert!(!package.join(".gitignore").exists());
    }

    #[test]
    fn named_python_sdk_regenerates_its_own_output_and_keeps_the_superseded_default() {
        let project = python_project("alien_sdk._generated");
        let previous = project.path().join("out/baml_sdk");
        baml_sdkgen_types::write_generated_output(
            &previous,
            vec![baml_sdkgen_types::GeneratedOutputFile::new(
                "__init__.py",
                "x = 1\n",
            )],
        )
        .unwrap();

        for _ in 0..2 {
            let result = build_bridges_for_project(project.path()).unwrap();
            assert!(matches!(result, crate::ExitCode::Success));
        }

        assert!(
            project
                .path()
                .join("out/alien_sdk/_generated/__init__.py")
                .is_file()
        );
        assert_eq!(
            fs::read_to_string(previous.join("__init__.py")).unwrap(),
            "x = 1\n"
        );
    }

    #[test]
    fn embedded_manifest_preserves_project_content_and_appends_owned_metadata() {
        let directory = tempfile::tempdir().unwrap();
        let original = "# keep this byte-for-byte\n[package]\nname = \"test\"\nversion = \"1.2.3-beta.4+build.5\"";
        fs::write(directory.path().join("baml.toml"), original).unwrap();

        let embedded = build_embedded_baml_toml(directory.path()).unwrap();

        assert!(embedded.starts_with(original));
        let parsed = embedded.parse::<toml_edit::DocumentMut>().unwrap();
        assert_eq!(
            parsed["__baml_codegen"]["metadata_version"].as_integer(),
            Some(1)
        );
        assert_eq!(
            parsed["__baml_codegen"]["toolchain"]["version"].as_str(),
            Some(baml_version::CANONICAL_VERSION)
        );
        assert_eq!(
            parsed["__baml_codegen"]["telemetry"]["recording_level"].as_str(),
            Some("medium")
        );
        assert_eq!(parsed["package"]["name"].as_str(), Some("test"));
        assert_eq!(
            parsed["package"]["version"].as_str(),
            Some("1.2.3-beta.4+build.5")
        );
        assert_eq!(
            fs::read_to_string(directory.path().join("baml.toml")).unwrap(),
            original
        );
    }

    #[test]
    fn embedded_manifest_rejects_the_reserved_codegen_table() {
        let directory = tempfile::tempdir().unwrap();
        fs::write(
            directory.path().join("baml.toml"),
            "[package]\nname = \"test\"\n\n[__baml_codegen]\nmetadata_version = 99\n",
        )
        .unwrap();

        let error = build_embedded_baml_toml(directory.path()).unwrap_err();

        assert!(error.to_string().contains("uses reserved table"));
    }

    #[test]
    fn embedded_manifest_bakes_the_bridge_policy_independently_of_pack() {
        use btel_settings::artifact::{
            ArtifactTelemetry, InitialFailureAction, InitialFailurePolicy,
        };

        let directory = tempfile::tempdir().unwrap();
        fs::write(
            directory.path().join("baml.toml"),
            r#"
[package]
name = "test"
[pack]
on_initial_telemetry_failure = "abort"
[pack.env_var_names]
BAML_TELEMETRY = "PACK_TELEMETRY"
[bridge]
on_initial_telemetry_failure = "warn"
initial_telemetry_warning_message = "Telemetry unavailable; continuing."
http_bodies = false
[bridge.env_var_names]
BAML_TELEMETRY = "ACME_TELEMETRY"
[bridge.py]
language = "python/pydantic"
naming_convention = "language"
"#,
        )
        .unwrap();
        let embedded: toml::Value = build_embedded_baml_toml(directory.path())
            .unwrap()
            .parse()
            .unwrap();
        let policy: ArtifactTelemetry = embedded["__baml_codegen"]["telemetry"]
            .clone()
            .try_into()
            .unwrap();
        assert_eq!(
            policy,
            ArtifactTelemetry {
                recording_level_envvar: Some("ACME_TELEMETRY".into()),
                initial_failure: InitialFailurePolicy {
                    action: InitialFailureAction::Warn,
                    warning_message: Some("Telemetry unavailable; continuing.".into()),
                },
                omit_http_bodies: true,
                ..Default::default()
            }
        );
    }

    #[test]
    fn add_parser_accepts_short_and_canonical_language_names() {
        assert_eq!(
            parse_bridge_language("python"),
            Ok(OutputType::PythonPydantic)
        );
        assert_eq!(
            parse_bridge_language("typescript"),
            Ok(OutputType::TypescriptNode)
        );
        for &output_type in OutputType::all() {
            assert_eq!(
                parse_bridge_language(output_type.add_name()),
                Ok(output_type)
            );
        }
    }

    #[test]
    fn add_bridge_preserves_manifest_and_uses_first_free_client_name() {
        let content = "# keep this comment\n[package]\nname = \"test\"\n\n[bridge.client1]\nlanguage = \"rust\"\nnaming_convention = \"preserve-case\"\n";
        let generator = Generator::from(OutputType::PythonPydantic);

        let (updated, name) = add_language_bridge_to_manifest(content, &generator, None).unwrap();

        assert_eq!(name, "client2");
        assert!(updated.contains("# keep this comment"));
        let manifest = baml_db::manifest::parse(&updated).unwrap();
        let added = manifest.bridge["client2"].get_ref();
        assert_eq!(
            added.language.as_ref().unwrap().get_ref(),
            "python/pydantic"
        );
        assert_eq!(
            added.naming_convention.as_ref().unwrap().get_ref(),
            "language"
        );
    }

    #[test]
    fn add_recipe_bridge_writes_recipe_and_destination() {
        let (updated, name) = add_recipe_bridge_to_manifest(
            "[package]\nname = \"test\"\n",
            Recipe::CloudflareWorkers,
            "./worker",
            None,
        )
        .unwrap();

        assert_eq!(name, "cloudflare_workers");
        let manifest = baml_db::manifest::parse(&updated).unwrap();
        let added = manifest.bridge["cloudflare_workers"].get_ref();
        assert_eq!(
            added.recipe.as_ref().unwrap().get_ref(),
            "cloudflare-workers"
        );
        assert_eq!(added.destination.as_deref(), Some("./worker"));
    }

    #[test]
    fn add_go_bridge_writes_required_import_path() {
        let mut generator = Generator::from(OutputType::Go);
        generator.sdk_import_path = Some("example.com/test/baml_sdk".to_string());

        let (updated, name) =
            add_language_bridge_to_manifest("[package]\nname = \"test\"\n", &generator, None)
                .unwrap();

        assert_eq!(name, "client1");
        let manifest = baml_db::manifest::parse(&updated).unwrap();
        let added = manifest.bridge["client1"].get_ref();
        assert_eq!(added.language.as_ref().unwrap().get_ref(), "go");
        assert_eq!(
            added.naming_convention.as_ref().unwrap().get_ref(),
            "language"
        );
        assert_eq!(
            added.sdk_import_path.as_ref().unwrap().get_ref(),
            "example.com/test/baml_sdk"
        );
    }

    #[test]
    fn add_command_updates_project_manifest() {
        let directory = tempfile::tempdir().unwrap();
        fs::write(
            directory.path().join("baml.toml"),
            "[package]\nname = \"test\"\n",
        )
        .unwrap();

        let result = AddBridgeArgs {
            package: Some("test".to_string()),
            language: Some(OutputType::TypescriptNode),
            recipe: None,
            destination: Some(PathBuf::from("../ts")),
            name: None,
            sdk_import_path: None,
        }
        .run(&CommandContext::for_test(Some(directory.path())))
        .unwrap();

        assert!(matches!(result.status, crate::ExitCode::Success));
        let updated = fs::read_to_string(directory.path().join("baml.toml")).unwrap();
        let manifest = baml_db::manifest::parse(&updated).unwrap();
        let added = manifest.bridge["client1"].get_ref();
        assert_eq!(
            added.language.as_ref().unwrap().get_ref(),
            "typescript/node"
        );
        assert_eq!(added.destination.as_deref(), Some("../ts"));
    }

    #[test]
    fn bridge_output_defaults_to_project_root() {
        let directory = tempfile::tempdir().unwrap();
        fs::write(
            directory.path().join("baml.toml"),
            "[package]\nname = \"test\"\n\n[bridge.rust]\nlanguage = \"rust\"\nnaming_convention = \"preserve-case\"\n",
        )
        .unwrap();

        let (bridges, diagnostics) = discover_bridges(directory.path());
        let generators = language_bridges(bridges);

        assert!(diagnostics.is_empty());
        assert_eq!(generators.len(), 1);
        assert_eq!(generators[0].output_dir, directory.path().join("baml_sdk"));
    }

    #[test]
    fn go_import_paths_reject_relative_empty_and_platform_specific_segments() {
        for invalid in [
            "",
            "/example.com/sdk",
            "example.com/sdk/",
            "example.com//sdk",
            "./sdk",
            "../sdk",
            "example.com/./sdk",
            "example.com/../sdk",
            "example.com\\project\\sdk",
            "example.com/project sdk",
        ] {
            assert!(!is_valid_go_import_path(invalid), "accepted {invalid:?}");
        }
        assert!(is_valid_go_import_path("example.com/project/baml_sdk"));
    }

    #[test]
    fn go_union_threshold_defaults_to_three_and_accepts_zero() {
        let (defaults, default_diags) = discover_with_manifest(&go_manifest(None));
        assert!(default_diags.is_empty(), "{default_diags:?}");
        assert_eq!(defaults[0].max_typed_union_arity, 3);

        let (disabled, disabled_diags) = discover_with_manifest(&go_manifest(Some(0)));
        assert!(disabled_diags.is_empty(), "{disabled_diags:?}");
        assert_eq!(disabled[0].max_typed_union_arity, 0);
    }

    #[test]
    fn negative_go_union_threshold_is_rejected() {
        let (_, diagnostics) = discover_with_manifest(&go_manifest(Some(-1)));
        assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
        assert!(
            format!("{diagnostics:?}").contains("zero or greater"),
            "{diagnostics:?}"
        );
    }

    #[test]
    fn go_union_threshold_on_non_go_bridge_is_rejected() {
        let manifest = "[package]\nname = \"test\"\n\n[bridge.ts]\nlanguage = \"typescript/node\"\nnaming_convention = \"preserve-case\"\nmax_typed_union_arity = 3\n";
        let (_, diagnostics) = discover_with_manifest(manifest);
        assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
        assert!(
            format!("{diagnostics:?}").contains("Go-only property"),
            "{diagnostics:?}"
        );
    }

    #[test]
    fn naming_convention_is_validated_for_every_output_type() {
        let manifest = |output_type: OutputType, convention: NamingConvention| {
            let sdk_import_path = if output_type == OutputType::Go {
                "sdk_import_path = \"example.com/test/baml_sdk\"\n"
            } else {
                ""
            };
            format!(
                "[package]\nname = \"test\"\n\n[bridge.client]\nlanguage = \"{output_type}\"\nnaming_convention = \"{convention}\"\n{sdk_import_path}"
            )
        };
        for &output_type in OutputType::all() {
            for convention in [NamingConvention::PreserveCase, NamingConvention::Language] {
                let (generators, diagnostics) =
                    discover_with_manifest(&manifest(output_type, convention));
                match output_type.naming_support() {
                    NamingSupport::Only(required) if required != convention => {
                        assert!(generators.is_empty(), "{output_type}");
                        assert_eq!(diagnostics.len(), 1, "{output_type}: {diagnostics:?}");
                        assert_eq!(
                            diagnostics[0].id,
                            baml_db::baml_compiler_diagnostics::DiagnosticId::InvalidGeneratorPropertyValue
                        );
                        assert_eq!(
                            diagnostics[0].message,
                            format!(
                                "bridge `client` with `language = \"{output_type}\"` requires `naming_convention = \"{required}\"`"
                            )
                        );
                    }
                    NamingSupport::Only(_) | NamingSupport::Either { .. } => {
                        assert_eq!(generators.len(), 1, "{output_type}: {diagnostics:?}");
                        assert_eq!(generators[0].naming_convention, convention);
                        assert!(diagnostics.is_empty(), "{output_type}: {diagnostics:?}");
                    }
                }
            }
        }
    }
}
