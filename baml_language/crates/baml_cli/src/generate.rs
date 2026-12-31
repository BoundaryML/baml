#![allow(clippy::print_stderr)]

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    str::FromStr,
};

use anyhow::{Context, Result, anyhow};
use baml_db::{
    FileId, Span,
    baml_compiler_diagnostics::{Diagnostic, DiagnosticId, DiagnosticPhase, Severity, render},
};
use baml_sdkgen_types::{
    ClientMode, ClientModeSupport, GeneratedOutputFile, Generator, NamingConvention, NamingSupport,
    OutputType, SkipWarning, write_generated_output,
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
    output::{Command, CommandContext, Outcome},
    project_load::{PackageArg, Scope, Selected},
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

/// Build or manage client SDK bridges.
///
/// Configured bridges live in `[bridge.<name>]` sections of `baml.toml`.
/// Use `baml bridge add` to add a language bridge, and `baml bridge build`
/// to build all configured bridges (or an ad-hoc one).
#[derive(Args, Clone, Debug)]
#[command(after_long_help = "\
Examples:
  Build all configured bridges:
    baml bridge build

  Build an ad-hoc Python bridge:
    baml bridge build --language python --destination ../

  Build bridges for one package of a workspace:
    baml bridge build -p auth

  Add a Python bridge to baml.toml:
    baml bridge add --language python --destination ../")]
pub struct BridgeArgs {
    #[command(subcommand)]
    pub command: BridgeCommand,
}

#[derive(Subcommand, Clone, Debug)]
pub enum BridgeCommand {
    /// Build configured `[bridge.<name>]` entries from baml.toml, or an ad-hoc
    /// language bridge.
    #[command(after_long_help = "\
Examples:
  Build all configured bridges in the current package:
    baml bridge build

  Build bridges for one package of a workspace:
    baml bridge build -p auth

  Build an ad-hoc Python bridge:
    baml bridge build --language python --destination ../")]
    Build(BridgeBuildArgs),

    /// Add a `[bridge.<name>]` section to baml.toml.
    #[command(after_long_help = "\
Examples:
  Add a Python bridge:
    baml bridge add --language python --destination ../

  Add a bridge to one package of a workspace:
    baml bridge add -p auth --language python --destination ../

  Add a Go bridge:
    baml bridge add --language go --destination ../ --sdk-import-path example.com/app/baml_sdk")]
    Add(AddBridgeArgs),
}

#[derive(Args, Clone, Debug, Default)]
pub struct BridgeBuildArgs {
    #[command(flatten)]
    pub telemetry: crate::embed_telemetry::EmbedTelemetryArgs,

    #[command(flatten)]
    pub compiler: crate::commands::CompilerArgs,

    #[command(flatten)]
    pub package: PackageArg,

    /// Build a single ad-hoc language bridge without reading `[bridge.*]` from `baml.toml`.
    #[arg(
        long,
        value_name = "LANGUAGE",
        value_parser = bridge_language_parser(),
        help_heading = "Bridge options"
    )]
    pub language: Option<OutputType>,

    /// Destination directory to write bridge output into.
    ///
    /// Overrides `destination` (and `package_name` subdirectory) when the
    /// package has one configured bridge, or sets the output directory for an
    /// ad-hoc build.
    #[arg(long, value_name = "PATH", help_heading = "Bridge options")]
    pub destination: Option<PathBuf>,

    /// Go module import path for an ad-hoc `--language go` bridge.
    #[arg(
        long,
        value_name = "IMPORT_PATH",
        requires = "language",
        help_heading = "Bridge options"
    )]
    pub sdk_import_path: Option<String>,

    /// Calling mode for an ad-hoc `--language` bridge (`async` or `sync`).
    #[arg(
        long,
        value_name = "MODE",
        requires = "language",
        help_heading = "Bridge options"
    )]
    pub client_mode: Option<ClientMode>,
    /// Generate SDK source files only without compiling the native shared library.
    #[arg(long, help_heading = "Bridge options")]
    pub sdk_only: bool,

    /// List every symbol a bridge skips, including the standard library's,
    /// instead of summarizing those in one line.
    #[arg(long, help_heading = "Bridge options")]
    pub show_all_skips: bool,
}

#[derive(Args, Clone, Debug)]
pub struct AddBridgeArgs {
    #[command(flatten)]
    pub package: PackageArg,

    /// Target SDK language (e.g. `python`, `typescript`, `go`, `rust`).
    #[arg(
        long,
        value_name = "LANGUAGE",
        value_parser = bridge_language_parser()
    )]
    pub language: OutputType,

    /// Destination directory stored in `[bridge.<name>].destination`.
    #[arg(long, value_name = "PATH")]
    pub destination: Option<PathBuf>,

    /// Optional table name for `[bridge.<name>]`.
    #[arg(long, value_name = "NAME")]
    pub name: Option<String>,

    /// Go module import path for the generated baml_sdk package.
    #[arg(long, value_name = "IMPORT_PATH")]
    pub sdk_import_path: Option<String>,

    /// Calling mode stored in `[bridge.<name>].client_mode` (`async` or `sync`).
    #[arg(long, value_name = "MODE")]
    pub client_mode: Option<ClientMode>,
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
    /// Required `client_mode` from the bridge section, when applicable to the
    /// target language (`None` for Go).
    client_mode: Option<ClientMode>,
    /// Required for Go so generated packages can import the SDK root and one
    /// another. Other bridges leave this unset.
    sdk_import_path: Option<String>,
    max_typed_union_arity: usize,
}

struct LanguageBridgeBuild<'a> {
    package: baml_db::SourceRoot,
    pkg_name: &'a str,
    from: &'a Path,
    source_files: &'a [baml_db::SourceFile],
    generators: &'a [LanguageBridgeDef],
    in_use: &'a [PathBuf],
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
        let scope = Scope::open(cx.project_dir.as_deref())?;
        let taken = outputs_of(&scope.packages);
        let package = scope.one(self.package.package.as_deref(), "baml bridge add")?;
        let toml_path = package.root.join("baml.toml");
        let Some(content) = &package.text else {
            anyhow::bail!(
                "`{}` has no baml.toml; run `baml init` before adding a bridge",
                package.root.display()
            );
        };

        if let Some(name) = self.name.as_deref() {
            validate_bridge_name(name)?;
        }

        let output_type = self.language;
        let mut generator = Generator::from(output_type);
        if let Some(mode) = self.client_mode {
            if !output_type.client_mode_support().supports(mode) {
                crate::usage_bail!(
                    "`--client-mode` is not supported for `{output_type}` (no async/sync split)"
                );
            }
            generator.client_mode = Some(mode);
        }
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
                crate::usage_bail!("the Go bridge requires `--sdk-import-path <MODULE>/baml_sdk`");
            }
            (_, Some(_)) => {
                crate::usage_bail!("`--sdk-import-path` is only valid for the Go bridge");
            }
            (_, None) => {}
        }

        if generator.output_dir.is_none() {
            let client = package_name::relative_directory(output_type, None);
            let is_taken = |dir: &Path| {
                let dir = baml_db::canonicalize_lossy(dir);
                taken.iter().any(|output| output.dir == dir)
            };
            let default = package.root.join(&client);
            if is_taken(&default) {
                let first =
                    next_free_bridge_name(&baml_db::manifest::parse(content)?, "client", None)?;
                let folder = std::iter::once(first)
                    .chain((2..).map(|index| format!("client{index}")))
                    .find(|folder| !is_taken(&package.root.join(folder).join(&client)))
                    .expect("there are more names than bridges");
                crate::reporter::print_note(format_args!(
                    "another bridge already writes to `{}`, so this one gets `destination = \
                     \"{folder}\"`",
                    default.display()
                ));
                generator.output_dir = Some(folder);
            }
        }

        let (updated, name) =
            add_language_bridge_to_manifest(content, &generator, self.name.as_deref())
                .with_context(|| format!("failed to update {}", toml_path.display()))?;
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
            OutputType::Go => "go",
            OutputType::Rust => "rust",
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
    if let Some(client_mode) = generator.client_mode {
        table.insert("client_mode", value(client_mode.to_string()));
    }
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

impl BridgeBuildArgs {
    fn run(&self, cx: &CommandContext) -> Result<Outcome<()>> {
        let reporter = Reporter::new();
        let scope = Scope::open(cx.project_dir.as_deref())?;
        let outputs = outputs_of(&scope.packages);
        let package = scope.one(self.package.package.as_deref(), "baml bridge build")?;
        // `SourceFile` paths are canonicalized by `ProjectDatabase`. Canonicalize
        // the root too so Windows short paths and `\\?\` paths can be relativized.
        let root = package.root.canonicalize().with_context(|| {
            format!("failed to resolve project root {}", package.root.display())
        })?;
        let (bridges, diagnostics) = self.bridges(&root, &package.name)?;
        self.refuse_shared_outputs(&package, &bridges, &outputs)?;
        let in_use: Vec<PathBuf> = outputs.into_iter().map(|output| output.dir).collect();
        reporter.status(
            "Building",
            format!("bridges with CLI version: {}", release_version()),
        );
        let code =
            self.build_package(&package, &root, bridges, &diagnostics, &in_use, &reporter)?;
        Ok(Outcome::new((), code))
    }

    /// The bridges to build for the package at `root`, each with the folder it
    /// writes to, and what is wrong with the configured ones.
    fn bridges(
        &self,
        root: &Path,
        package: &str,
    ) -> Result<(Vec<LanguageBridgeDef>, Vec<Diagnostic>)> {
        if let Some(output_type) = self.language {
            let bridge = self.ad_hoc_language_bridge(output_type, root)?;
            return Ok((vec![bridge], Vec::new()));
        }
        let (mut bridges, diagnostics) = discover_bridges(root);
        if let Some(destination) = &self.destination {
            if bridges.len() > 1 {
                let names: Vec<_> = bridges
                    .iter()
                    .map(|bridge| format!("`[bridge.{}]`", bridge.name))
                    .collect();
                crate::usage_bail!(
                    "`--destination` is one folder, and `{package}` has {} bridges ({}), so each \
                     would replace the one before it. Nothing was generated. Leave it out and set \
                     `destination` in each bridge's section, or build one bridge with `--language`.",
                    names.len(),
                    names.join(", ")
                );
            }
            for bridge in &mut bridges {
                bridge.output_dir = absolute_destination(destination)?;
            }
        }
        Ok((bridges, diagnostics))
    }

    /// Refuse to build `bridges` for `package` when one of them
    /// writes to the same folder as another configured bridge, of its own or of
    /// another package: the last one would replace the other's output.
    fn refuse_shared_outputs(
        &self,
        package: &Selected,
        bridges: &[LanguageBridgeDef],
        outputs: &[Output],
    ) -> Result<()> {
        for bridge in bridges {
            let dir = baml_db::canonicalize_lossy(&bridge.output_dir);
            let is_itself = |output: &Output| {
                self.language.is_none()
                    && output.package == package.root
                    && output.bridge == bridge.name
            };
            let Some(other) = outputs
                .iter()
                .find(|output| output.dir == dir && !is_itself(output))
            else {
                continue;
            };
            let label = match self.language {
                Some(language) => format!("`--language {language}`"),
                None => bridge_label(bridge, package),
            };
            let fix = if self.language.is_some() || self.destination.is_some() {
                "Pass another `--destination`."
            } else {
                "Give one of them another `destination` or `package_name`."
            };
            anyhow::bail!(
                "{label} and {} both write to `{}`, so one would replace the other. Nothing was \
                 generated. {fix}",
                other.label,
                dir.display(),
            );
        }
        Ok(())
    }

    /// Build the bridges of one package. `in_use` are the folders that
    /// packages write bridges to.
    fn build_package(
        &self,
        selected: &Selected,
        from: &Path,
        language_bridges: Vec<LanguageBridgeDef>,
        bridge_diags: &[Diagnostic],
        in_use: &[PathBuf],
        reporter: &Reporter,
    ) -> Result<ExitCode> {
        let session = crate::project_session::ProjectSession::open_package(selected)?;
        if session.is_empty() {
            crate::reporter::print_error(format_args!(
                "no .baml files found in {}",
                session.root().display()
            ));
            return Ok(ExitCode::Failure);
        }
        session.prime();
        let pkg_name = session.resolved.package.name.clone();
        let (mut db, package) = (session.db, session.package);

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
            return Ok(ExitCode::Failure);
        }

        if !bridge_diags.is_empty() {
            let mut sources = HashMap::new();
            let mut file_paths = HashMap::new();
            for sf in &source_files {
                let file_id = sf.file_id(&db);
                sources.insert(file_id, sf.written_text(&db).to_string());
                file_paths.insert(file_id, db.file_location(*sf).to_path_buf());
            }
            let toml_path = from.join("baml.toml");
            let config = crate::output::diagnostic_render_config([toml_path.as_path()]);
            if let Ok(content) = std::fs::read_to_string(&toml_path) {
                sources.insert(manifest_file_id(), content);
                file_paths.insert(manifest_file_id(), toml_path);
            }
            let rendered = render::render_diagnostics(bridge_diags, &sources, &file_paths, &config);
            eprintln!("{rendered}");
            crate::reporter::print_error(format_args!(
                "nothing was generated for `{pkg_name}`: fix the bridges in `{}`",
                from.join("baml.toml").display()
            ));
            return Ok(ExitCode::Failure);
        }
        if language_bridges.is_empty() {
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
                eprintln!("  client_mode = \"async\"");
            }
            return Ok(ExitCode::Failure);
        }

        let total_files = self.build_language_bridges(
            &mut db,
            LanguageBridgeBuild {
                package,
                pkg_name: &pkg_name,
                from,
                source_files: &source_files,
                generators: &language_bridges,
                in_use,
            },
            reporter,
        )?;

        if total_files == 0 {
            crate::reporter::print_error("no files generated (no supported bridges found)");
            return Ok(ExitCode::Failure);
        }

        reporter.finish("Finished", format!("generated {total_files} file(s)"));
        Ok(ExitCode::Success)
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
        let client_mode = match self.client_mode {
            Some(mode) if output_type.client_mode_support().supports(mode) => Some(mode),
            Some(_) => {
                crate::usage_bail!(
                    "`--client-mode` is not supported for `{output_type}` (no async/sync split)"
                );
            }
            None => generator.client_mode,
        };
        let output_root = match &self.destination {
            Some(destination) => absolute_destination(destination)?,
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
            client_mode,
            sdk_import_path,
            max_typed_union_arity: if output_type == OutputType::Go {
                sdkgen_go::DEFAULT_NATIVE_MAX_TYPED_UNION_ARITY
            } else {
                sdkgen_go::DEFAULT_MAX_TYPED_UNION_ARITY
            },
        })
    }

    fn build_language_bridges(
        &self,
        db: &mut baml_db::ProjectDatabase,
        build: LanguageBridgeBuild<'_>,
        reporter: &Reporter,
    ) -> Result<usize> {
        let LanguageBridgeBuild {
            package,
            pkg_name,
            from,
            source_files,
            generators,
            in_use,
        } = build;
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

        let pool = crate::sdk_pool::symbol_pool(db, package)?;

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
                let path = db.file_location(*source_file);
                let relative_path = path.strip_prefix(&source_root).with_context(|| {
                    format!(
                        "BAML source {} is outside {}",
                        path.display(),
                        source_root.display()
                    )
                })?;
                Ok((
                    relative_path.to_path_buf(),
                    source_file.written_text(db).to_string(),
                ))
            })
            .collect::<Result<Vec<_>>>()?;

        let mut total_files = 0;

        for generator in generators {
            if generator.package_name.is_some() {
                package_name::ensure_claimable(&generator.name, &generator.output_dir)?;
            }
        }

        for generator in generators {
            let output_dir = &generator.output_dir;
            reporter.spin("Generating", &generator.name);

            let mut identifier_renames = Vec::new();
            let mut rust_renames: Vec<sdkgen_rust::Rename> = Vec::new();
            let generated: Vec<(PathBuf, Vec<u8>)> = match generator.output_type {
                OutputType::PythonPydantic | OutputType::PythonPydanticV1 => {
                    let lib_stem =
                        python_ts_native_lib_stem(pkg_name, generator.package_name.as_deref());
                    let generated = sdkgen_python_pydantic2::generate_native_with_lib_stem(
                        &pool,
                        &user_baml_files,
                        generator.naming_convention,
                        generator
                            .client_mode
                            .expect("validated Python bridge must have client_mode"),
                        Some(&lib_stem),
                    );
                    report_skipped(
                        reporter,
                        "Python (native)",
                        &generated.skipped,
                        self.show_all_skips,
                    );
                    identifier_renames = generated.renames;
                    generated
                        .files
                        .into_iter()
                        .map(|(path, content)| (path, content.into_bytes()))
                        .collect()
                }
                OutputType::TypescriptNode => {
                    let lib_stem =
                        python_ts_native_lib_stem(pkg_name, generator.package_name.as_deref());
                    let generated =
                        sdkgen_typescript_shared::sdkgen_typescript::generate_native_with_lib_stem(
                            &pool,
                            generator.naming_convention,
                            generator
                                .client_mode
                                .expect("validated TypeScript bridge must have client_mode"),
                            Some(&lib_stem),
                        );
                    report_skipped(
                        reporter,
                        "TypeScript (native)",
                        &generated.skipped,
                        self.show_all_skips,
                    );
                    generated
                        .files
                        .into_iter()
                        .map(|(path, content)| (path, content.into_bytes()))
                        .collect()
                }
                OutputType::Rust => {
                    let crate_name = generator
                        .package_name
                        .as_deref()
                        .unwrap_or(sdkgen_rust::DEFAULT_LIB_NAME);
                    let generated = sdkgen_rust::to_source_code_for_backend(
                        &pool,
                        &[],
                        Some(&embedded_baml_toml),
                        &sdkgen_rust::RustGenOptions {
                            naming_convention: generator.naming_convention,
                            client_mode: generator
                                .client_mode
                                .expect("validated Rust bridge must have client_mode"),
                            package_name: crate_name.to_string(),
                            lib_name: crate_name.to_string(),
                            runtime_dep: format!("\"={}\"", baml_version::CANONICAL_VERSION),
                            manifest_extra: None,
                            edition: "2024".to_string(),
                        },
                        baml_sdkgen_types::Backend::Native,
                    );
                    report_skipped(reporter, "Rust", &generated.warnings, self.show_all_skips);
                    rust_renames = generated.renames;
                    generated
                        .files
                        .into_iter()
                        .map(|(path, content)| (path, content.into_bytes()))
                        .collect()
                }
                OutputType::Go => {
                    let go_lib_stem =
                        go_native_lib_stem(pkg_name, generator.package_name.as_deref());
                    // `baml build --shared` names the library per bridge so
                    // multiple Go SDKs in one binary never collide on DLL/so
                    // basename.
                    let generated = sdkgen_go::try_to_source_code(
                        &pool,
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
                        Some(&go_lib_stem),
                    )
                    .map_err(|error| anyhow!("failed to generate Go SDK: {error}"))?;
                    report_skipped(reporter, "Go", &generated.warnings, self.show_all_skips);
                    generated
                        .files
                        .into_iter()
                        .map(|(path, content)| (path, content.into_bytes()))
                        .collect()
                }
            };

            let output = generated
                .into_iter()
                .map(|(path, contents)| GeneratedOutputFile::new(path, contents))
                .collect();
            let report = write_generated_output(output_dir, output).with_context(|| {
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
                    identifier_renames.len() + rust_renames.len(),
                    output_dir,
                ),
            );
            for rename in &rust_renames {
                reporter.status(
                    "Renamed",
                    format!(
                        "function `{}`: `{}` → `{}` ({})",
                        rename.fqn, rename.original, rename.generated, rename.reason,
                    ),
                );
            }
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
                    package_name::superseded_default_output(&generator.output_root, in_use)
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

        if !self.sdk_only {
            let target_triple = crate::native_link::host_target_triple();
            let mut native_lib_targets: Vec<PathBuf> = Vec::new();
            for generator in generators {
                if let Some(filename) = native_shared_lib_filename(
                    generator.output_type,
                    pkg_name,
                    generator.package_name.as_deref(),
                    &target_triple,
                ) {
                    let lib_path = generator.output_dir.join(filename);
                    if !native_lib_targets.contains(&lib_path) {
                        native_lib_targets.push(lib_path);
                    }
                }
            }
            if !native_lib_targets.is_empty() {
                build_and_install_native_shared_libraries(
                    db,
                    package,
                    pkg_name,
                    &target_triple,
                    &native_lib_targets,
                    reporter,
                )?;
                total_files += native_lib_targets.len();
            }
        }

        Ok(total_files)
    }
}

fn sanitize_lib_stem(raw: &str) -> String {
    raw.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

fn python_ts_native_lib_stem(pkg_name: &str, package_name: Option<&str>) -> String {
    let pkg = sanitize_lib_stem(pkg_name);
    match package_name {
        Some(name) => format!("baml_{pkg}_{}", sanitize_lib_stem(name)),
        None => format!("baml_{pkg}"),
    }
}

fn go_native_lib_stem(pkg_name: &str, package_name: Option<&str>) -> String {
    let pkg = sanitize_lib_stem(pkg_name);
    match package_name {
        Some(name) => format!("{pkg}_{}", sanitize_lib_stem(name)),
        None => pkg,
    }
}

/// Default shared library filename discovered by each language's native SDK runtime.
fn native_shared_lib_filename(
    output_type: OutputType,
    pkg_name: &str,
    package_name: Option<&str>,
    target_triple: &str,
) -> Option<String> {
    let ext = if target_triple.contains("apple-darwin") {
        "dylib"
    } else if crate::native_link::is_windows_msvc(target_triple) {
        "dll"
    } else {
        "so"
    };
    match output_type {
        OutputType::PythonPydantic | OutputType::PythonPydanticV1 | OutputType::TypescriptNode => {
            let stem = python_ts_native_lib_stem(pkg_name, package_name);
            Some(format!("{stem}.{ext}"))
        }
        OutputType::Go => {
            let stem = go_native_lib_stem(pkg_name, package_name);
            Some(format!("lib{stem}.{ext}"))
        }
        OutputType::Rust => {
            let stem = package_name.unwrap_or(sdkgen_rust::DEFAULT_LIB_NAME);
            if crate::native_link::is_windows_msvc(target_triple) {
                Some(format!("{stem}.dll"))
            } else {
                Some(format!("lib{stem}.{ext}"))
            }
        }
    }
}

/// Compiles the native shared library once for `target_triple` and installs it
/// into each native bridge output path in `targets`.
fn build_and_install_native_shared_libraries(
    db: &baml_db::ProjectDatabase,
    package: baml_db::SourceRoot,
    pkg_name: &str,
    target_triple: &str,
    targets: &[PathBuf],
    reporter: &Reporter,
) -> Result<()> {
    let world = baml_db::CheckedWorld::collect(db, package)
        .map_err(|e| anyhow!("cannot build native shared library: {e}"))?;
    let mut linked = world
        .compile_linked_mir(baml_bcu::mir::OptLevel::Zero)
        .map_err(|e| anyhow!("compilation failed: {e}"))?;
    let plan = crate::boundary_manifest::plan_exports_with(&linked, None);
    let manifest = crate::boundary_manifest::manifest_json(&linked, &plan);
    let roots = baml_cranelift::CompileRoots {
        funcs: plan.funcs.iter().map(|(f, _)| *f).collect(),
        types: plan.types.clone(),
        globals: Vec::new(),
    };
    crate::native_build::optimize_for_roots(
        &mut linked,
        &roots,
        crate::project_session::CLI_OPT_LEVEL,
    );
    let config = crate::native_build::NativeBuildConfig {
        target_triple,
        profile: crate::native_build::NativeBuildProfile::Release,
        opt_level: crate::project_session::CLI_OPT_LEVEL,
        runtime_lib: None,
        std_lib_dir: None,
        rust: crate::rust::RustOptions::default(),
        for_macros: false,
        ignore_env: false,
        reporter,
    };
    let primary = &targets[0];
    reporter.spin("Building", format!("native shared library for {pkg_name}"));
    crate::native_build::build_native_boundary_shared_library(
        db, package, &linked, &roots, &manifest, None, primary, &config,
    )?;
    reporter.status(
        "Built",
        format!("{} ({target_triple}, native, shared)", primary.display()),
    );
    for extra in &targets[1..] {
        if let Some(parent) = extra.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("failed to create {}", parent.display()))?;
        }
        let tmp = extra.with_extension(format!("{}.tmp", std::process::id()));
        std::fs::copy(primary, &tmp).with_context(|| {
            format!(
                "failed to copy native shared library to {}",
                extra.display()
            )
        })?;
        std::fs::rename(&tmp, extra).with_context(|| {
            format!(
                "failed to install native shared library at {}",
                extra.display()
            )
        })?;
        reporter.status(
            "Installed",
            format!("{} ({target_triple}, native, shared)", extra.display()),
        );
    }
    Ok(())
}

/// A folder that a bridge of a package writes to.
struct Output {
    /// The package's folder.
    package: PathBuf,
    /// The name of the bridge.
    bridge: String,
    /// `[bridge.<name>]` of the package called so, for messages.
    label: String,
    dir: PathBuf,
}

fn outputs_of(packages: &[Selected]) -> Vec<Output> {
    packages
        .iter()
        .flat_map(|package| {
            let (bridges, _) = discover_bridges(&package.root);
            bridges.into_iter().map(|generator| Output {
                package: package.root.clone(),
                label: bridge_label(&generator, package),
                dir: baml_db::canonicalize_lossy(&generator.output_dir),
                bridge: generator.name,
            })
        })
        .collect()
}

fn bridge_label(bridge: &LanguageBridgeDef, package: &Selected) -> String {
    format!("`[bridge.{}]` of `{}`", bridge.name, package.name)
}

/// `--destination`, which is relative to where the command runs.
fn absolute_destination(requested: &Path) -> Result<PathBuf> {
    Ok(std::env::current_dir()
        .context("failed to resolve the current directory for bridge output")?
        .join(requested))
}

/// A bridge left these symbols out of its SDK; say so instead of letting
/// them disappear. Each skip in the project's own package gets its own line.
/// Dependency skips, in practice hundreds from the standard library, collapse
/// into one line unless `show_all` asks for the list.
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
fn discover_bridges(root: &Path) -> (Vec<LanguageBridgeDef>, Vec<Diagnostic>) {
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
        let client_mode = match output_type.map(OutputType::client_mode_support) {
            Some(ClientModeSupport::NotApplicable) => {
                if let Some(value) = entry.client_mode.as_ref() {
                    let output_type = output_type.expect("Some branch");
                    diags.push(
                        Diagnostic::error(
                            DiagnosticId::InvalidGeneratorPropertyValue,
                            format!(
                                "bridge `{name}` sets `client_mode` on `{output_type}`, which has no async/sync split"
                            ),
                        )
                        .with_primary(
                            Span {
                                file_id: manifest_file_id(),
                                range: to_text_range(value.span()),
                            },
                            format!("remove `client_mode` for `{output_type}`"),
                        )
                        .with_phase(DiagnosticPhase::Validation),
                    );
                    Err(())
                } else {
                    Ok(None)
                }
            }
            Some(ClientModeSupport::Either { .. }) => parse_required_property::<ClientMode>(
                name,
                "client_mode",
                entry.client_mode.as_ref(),
                r#""async" or "sync""#,
                table_range,
                &mut diags,
            )
            .map(Some)
            .ok_or(()),
            None => Err(()),
        };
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
        let explicit_max_typed_union_arity = if matches!(output_type, Some(OutputType::Go)) {
            match entry.max_typed_union_arity.as_ref() {
                None => None,
                Some(value) if *value.get_ref() >= 0 => Some(*value.get_ref() as usize),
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
                    None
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
            None
        };
        let package_name = match (output_type, entry.package_name.as_ref()) {
            (Some(output_type), Some(value)) => {
                parse_package_name(name, output_type, value, &mut diags)
            }
            (_, None) => Ok(None),
            (None, Some(_)) => Err(()),
        };

        let (Some(output_type), Some(naming_convention), Ok(client_mode), Ok(package_name)) =
            (output_type, naming_convention, client_mode, package_name)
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

        let max_typed_union_arity =
            explicit_max_typed_union_arity.unwrap_or(if matches!(output_type, OutputType::Go) {
                sdkgen_go::DEFAULT_NATIVE_MAX_TYPED_UNION_ARITY
            } else {
                sdkgen_go::DEFAULT_MAX_TYPED_UNION_ARITY
            });
        bridges.push(LanguageBridgeDef {
            name: name.clone(),
            output_type,
            output_root,
            output_dir,
            package_name,
            naming_convention,
            client_mode,
            sdk_import_path,
            max_typed_union_arity,
        });
    }

    (bridges, diags)
}

fn parse_required_language(
    bridge_name: &str,
    value: Option<&Spanned<String>>,
    table_range: TextRange,
    diags: &mut Vec<Diagnostic>,
) -> Option<OutputType> {
    let names: Vec<_> = all_language_names()
        .iter()
        .map(|name| format!("\"{name}\""))
        .collect();
    let expected = format!("one of: {}", names.join(", "));
    let Some(value) = value else {
        diags.push(
            Diagnostic::error(
                DiagnosticId::MissingGeneratorProperty,
                format!(
                    "bridge `{bridge_name}` is missing required property `language` (expected {expected})"
                ),
            )
            .with_primary(
                Span {
                    file_id: manifest_file_id(),
                    range: table_range,
                },
                "missing `language`",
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
        AddBridgeArgs, BridgeBuildArgs, ClientMode, ClientModeSupport, Diagnostic, Generator,
        LanguageBridgeDef, NamingConvention, NamingSupport, OutputType,
        add_language_bridge_to_manifest, build_embedded_baml_toml, discover_bridges,
        generated_status, is_valid_go_import_path, parse_bridge_language,
    };
    use crate::output::CommandContext;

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
        discover_bridges(directory.path())
    }

    #[test]
    fn bridge_manifest_rejects_removed_backend_key_as_unrecognized() {
        let (bridges, diags) = discover_with_manifest(
            "[package]\nname = \"test\"\n\n\
             [bridge.py]\nlanguage = \"python\"\nnaming_convention = \"language\"\nclient_mode = \"async\"\n\n\
             [bridge.ts]\nlanguage = \"typescript\"\nnaming_convention = \"preserve-case\"\nclient_mode = \"async\"\n\n\
             [bridge.go]\nlanguage = \"go\"\nnaming_convention = \"language\"\nsdk_import_path = \"example.com/app/baml_sdk\"\n\n\
             [bridge.rs]\nlanguage = \"rust\"\nnaming_convention = \"language\"\nclient_mode = \"async\"\n",
        );
        assert!(diags.is_empty(), "unexpected diagnostics: {diags:?}");
        assert_eq!(bridges.len(), 4);

        let manifest = baml_db::manifest::parse(
            "[package]\nname = \"test\"\n\n\
             [bridge.legacy]\nlanguage = \"python\"\nnaming_convention = \"language\"\nclient_mode = \"async\"\nbackend = \"native\"\n",
        )
        .unwrap();
        let warnings = baml_db::manifest::unknown_field_warnings(&manifest);
        assert_eq!(
            warnings,
            vec!["ignoring unrecognized key `backend` in [bridge.legacy]"]
        );
    }

    #[test]
    fn bridge_output_directories_use_the_shared_convention() {
        let directory = tempfile::tempdir().unwrap();
        fs::write(
            directory.path().join("baml.toml"),
            "[package]\nname = \"test\"\n\n[bridge.rust_default]\nlanguage = \"rust\"\nnaming_convention = \"language\"\nclient_mode = \"async\"\n\n[bridge.rust_explicit]\nlanguage = \"rust\"\ndestination = \"generated\"\nnaming_convention = \"language\"\nclient_mode = \"async\"\n\n[bridge.python]\nlanguage = \"python/pydantic\"\nnaming_convention = \"preserve-case\"\nclient_mode = \"async\"\n",
        )
        .unwrap();

        let (generators, diagnostics) = discover_bridges(directory.path());

        assert!(diagnostics.is_empty(), "{diagnostics:?}");
        let output_for = |name: &str| {
            &generators
                .iter()
                .find(|generator| generator.name == name)
                .unwrap()
                .output_dir
        };
        assert_eq!(
            output_for("rust_default"),
            &directory.path().join("baml_sdk")
        );
        assert_eq!(
            output_for("rust_explicit"),
            &directory.path().join("generated").join("baml_sdk")
        );
        assert_eq!(output_for("python"), &directory.path().join("baml_sdk"));
    }

    fn python_manifest(package_name: &str) -> String {
        format!(
            "[package]\nname = \"test_app\"\n\n[bridge.py]\nlanguage = \"python/pydantic\"\nnaming_convention = \"language\"\nclient_mode = \"async\"\ndestination = \"out\"\npackage_name = \"{package_name}\"\n"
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

        let (generators, diagnostics) = discover_bridges(directory.path());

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

    fn manifest_with_package_name(output_type: OutputType, extra: &str) -> String {
        let naming_convention = output_type.naming_support().default_convention();
        let client_mode = output_type
            .client_mode_support()
            .default_mode()
            .map(|mode| format!("client_mode = \"{mode}\"\n"))
            .unwrap_or_default();
        format!(
            "[package]\nname = \"test\"\n\n[bridge.client]\nlanguage = \"{output_type}\"\nnaming_convention = \"{naming_convention}\"\n{client_mode}destination = \"out\"\npackage_name = \"alien_api\"\n{extra}"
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
        ] {
            let directory = tempfile::tempdir().unwrap();
            fs::write(
                directory.path().join("baml.toml"),
                manifest_with_package_name(output_type, extra),
            )
            .unwrap();

            let (generators, diagnostics) = discover_bridges(directory.path());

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
        BridgeBuildArgs {
            sdk_only: true,
            ..Default::default()
        }
        .run(&CommandContext::for_test(Some(project)))
        .map(|outcome| outcome.status)
    }

    fn python_project(package_name: &str) -> tempfile::TempDir {
        let project = tempfile::tempdir().unwrap();
        fs::create_dir_all(project.path().join("baml_src")).unwrap();
        fs::write(
            project.path().join("baml_src/main.baml"),
            "class Person {\n  name: string\n}\n\nfunction Echo(p: Person) -> Person {\n  p\n}\n",
        )
        .unwrap();
        fs::write(
            project.path().join("baml.toml"),
            python_manifest(package_name),
        )
        .unwrap();
        project
    }

    const TWO_BRIDGES: &str = "[package]\nname = \"test_app\"\n\n\
        [bridge.py]\nlanguage = \"python\"\nnaming_convention = \"language\"\nclient_mode = \"async\"\n\n\
        [bridge.ts]\nlanguage = \"typescript\"\nnaming_convention = \"preserve-case\"\nclient_mode = \"async\"\ndestination = \"ts\"\n";

    /// Builds with `args`, which has to be refused before anything is written.
    fn refused(project: &Path, args: BridgeBuildArgs) -> String {
        let before = python_files(project);
        let error = BridgeBuildArgs {
            sdk_only: true,
            ..args
        }
        .run(&CommandContext::for_test(Some(project)))
        .unwrap_err();
        assert_eq!(python_files(project), before);
        error.to_string()
    }

    #[test]
    fn one_destination_for_several_bridges_is_refused() {
        let project = python_project("unused");
        fs::write(project.path().join("baml.toml"), TWO_BRIDGES).unwrap();
        let out = project.path().join("elsewhere");

        let error = refused(
            project.path(),
            BridgeBuildArgs {
                destination: Some(out.clone()),
                ..Default::default()
            },
        );

        assert!(
            error.contains("2 bridges (`[bridge.py]`, `[bridge.ts]`)"),
            "{error}"
        );
        assert!(!out.exists());
    }

    #[test]
    fn an_ad_hoc_bridge_does_not_replace_a_configured_one() {
        let project = python_project("unused");
        fs::write(project.path().join("baml.toml"), TWO_BRIDGES).unwrap();
        build_bridges_for_project(project.path()).unwrap();
        let ad_hoc = |destination: Option<PathBuf>| BridgeBuildArgs {
            language: Some(OutputType::TypescriptNode),
            destination,
            sdk_only: true,
            ..Default::default()
        };

        let error = refused(project.path(), ad_hoc(None));
        assert!(
            error.contains("`--language typescript/node` and `[bridge.py]` of `test_app`"),
            "{error}"
        );
        let error = refused(project.path(), ad_hoc(Some(project.path().join("ts"))));
        assert!(error.contains("`[bridge.ts]` of `test_app`"), "{error}");

        let elsewhere = project.path().join("elsewhere");
        ad_hoc(Some(elsewhere.clone()))
            .run(&CommandContext::for_test(Some(project.path())))
            .unwrap();
        assert!(elsewhere.join("baml_sdk/index.ts").is_file());
    }

    #[test]
    fn a_destination_override_can_be_the_folder_the_bridge_has() {
        let project = python_project("alien_sdk");
        let args = BridgeBuildArgs {
            destination: Some(project.path().join("out/alien_sdk")),
            sdk_only: true,
            ..Default::default()
        };
        for _ in 0..2 {
            args.run(&CommandContext::for_test(Some(project.path())))
                .unwrap();
        }
        assert!(project.path().join("out/alien_sdk/__init__.py").is_file());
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
        assert!(sdk.join("_baml_native.py").is_file());
        assert!(sdk.join("_baml_codecs.py").is_file());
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
            "class Ticket {\n  title: string\n}\n\nfunction ClassifyTicket(text: string) -> Ticket {\n  Ticket { title: text }\n}\n",
        )
        .unwrap();
        fs::write(
            project.path().join("baml.toml"),
            "[package]\nname = \"test_app\"\n\n\
             [bridge.py]\nlanguage = \"python/pydantic\"\nnaming_convention = \"language\"\nclient_mode = \"async\"\ndestination = \"py\"\n\n\
             [bridge.ts]\nlanguage = \"typescript/node\"\nnaming_convention = \"preserve-case\"\nclient_mode = \"async\"\ndestination = \"ts\"\n",
        )
        .unwrap();

        let result = build_bridges_for_project(project.path()).unwrap();

        assert!(matches!(result, crate::ExitCode::Success));
        for (topic, sdk_file, async_decl, sync_decl, name) in [
            (
                "python",
                "py/baml_sdk/__init__.pyi",
                "\nasync def classify_ticket(",
                "classify_ticket_sync",
                "classify_ticket",
            ),
            (
                "typescript",
                "ts/baml_sdk/index.ts",
                "\nexport const ClassifyTicket = (async (",
                "ClassifyTicket_sync",
                "ClassifyTicket",
            ),
        ] {
            let sdk = fs::read_to_string(project.path().join(sdk_file)).unwrap();
            assert!(sdk.contains(async_decl), "{sdk_file}: {sdk}");
            assert!(!sdk.contains(sync_decl), "{sdk_file}: {sdk}");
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
            assert!(!text.contains(&format!("{name}_sync")), "{topic}: {text}");
        }
    }

    #[test]
    fn named_rust_go_and_typescript_sdks_carry_their_name() {
        let project = python_project("unused");
        fs::write(
            project.path().join("baml.toml"),
            "[package]\nname = \"test_app\"\n\n\
             [bridge.rs]\nlanguage = \"rust\"\nnaming_convention = \"language\"\nclient_mode = \"async\"\ndestination = \"rust\"\npackage_name = \"alien_api\"\n\n\
             [bridge.go]\nlanguage = \"go\"\nnaming_convention = \"language\"\ndestination = \"go\"\npackage_name = \"alien_api\"\nsdk_import_path = \"example.com/test/alien_api\"\n\n\
             [bridge.ts]\nlanguage = \"typescript/node\"\nnaming_convention = \"preserve-case\"\nclient_mode = \"async\"\ndestination = \"ts\"\npackage_name = \"alien-api\"\n",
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
            "[package]\nname = \"test_app\"\n\n\
             [bridge.a]\nlanguage = \"python/pydantic\"\nnaming_convention = \"language\"\nclient_mode = \"async\"\ndestination = \"out\"\npackage_name = \"first_sdk\"\n\n\
             [bridge.b]\nlanguage = \"python/pydantic\"\nnaming_convention = \"language\"\nclient_mode = \"async\"\ndestination = \"out\"\npackage_name = \"alien_sdk\"\n",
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
name = "test_app"
[telemetry.build]
on_initial_telemetry_failure = "abort"
[telemetry.build.env_var_names]
BAML_TELEMETRY = "PACK_TELEMETRY"
[telemetry.bridge]
on_initial_telemetry_failure = "warn"
initial_telemetry_warning_message = "Telemetry unavailable; continuing."
http_bodies = false
[telemetry.bridge.env_var_names]
BAML_TELEMETRY = "ACME_TELEMETRY"
[bridge.py]
language = "python/pydantic"
naming_convention = "language"
client_mode = "async"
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
        let content = "# keep this comment\n[package]\nname = \"test\"\n\n[bridge.client1]\nlanguage = \"rust\"\nnaming_convention = \"preserve-case\"\nclient_mode = \"async\"\n";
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
        assert_eq!(added.client_mode.as_ref().unwrap().get_ref(), "async");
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
        assert_eq!(added.client_mode, None);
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
            "[package]\nname = \"test_app\"\n",
        )
        .unwrap();
        fs::create_dir(directory.path().join("baml_src")).unwrap();

        let result = AddBridgeArgs {
            package: crate::project_load::PackageArg {
                package: Some("test_app".to_string()),
            },
            language: OutputType::TypescriptNode,
            destination: Some(PathBuf::from("../ts")),
            name: None,
            sdk_import_path: None,
            client_mode: None,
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
        assert_eq!(added.client_mode.as_ref().unwrap().get_ref(), "async");
        assert_eq!(added.destination.as_deref(), Some("../ts"));
    }

    #[test]
    fn bridge_output_defaults_to_project_root() {
        let directory = tempfile::tempdir().unwrap();
        fs::write(
            directory.path().join("baml.toml"),
            "[package]\nname = \"test\"\n\n[bridge.rust]\nlanguage = \"rust\"\nnaming_convention = \"preserve-case\"\nclient_mode = \"async\"\n",
        )
        .unwrap();

        let (generators, diagnostics) = discover_bridges(directory.path());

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
    fn go_union_threshold_defaults_to_unlimited_and_accepts_explicit_limit() {
        let (defaults, default_diags) = discover_with_manifest(&go_manifest(None));
        assert!(default_diags.is_empty(), "{default_diags:?}");
        assert_eq!(
            defaults[0].max_typed_union_arity,
            sdkgen_go::DEFAULT_NATIVE_MAX_TYPED_UNION_ARITY
        );

        let (limited, limited_diags) = discover_with_manifest(&go_manifest(Some(3)));
        assert!(limited_diags.is_empty(), "{limited_diags:?}");
        assert_eq!(limited[0].max_typed_union_arity, 3);
    }

    /// Every language the error offers is one that `language` accepts.
    #[test]
    fn an_unknown_language_is_answered_with_the_known_ones() {
        for language in ["language = \"java\"\n", ""] {
            let (_, diagnostics) = discover_with_manifest(&format!(
                "[package]\nname = \"test\"\n\n[bridge.x]\n{language}\
                 naming_convention = \"language\"\nclient_mode = \"async\"\n"
            ));
            let message = &diagnostics[0].message;
            let (_, offered) = message.split_once("one of: ").unwrap();
            let offered: Vec<_> = offered.split('"').skip(1).step_by(2).collect();
            assert_eq!(offered, super::all_language_names(), "{message}");
            for name in offered {
                parse_bridge_language(name).unwrap();
            }
        }
    }

    #[test]
    fn ad_hoc_options_need_a_language() {
        use clap::Parser as _;
        #[derive(clap::Parser)]
        struct Cli {
            #[command(flatten)]
            _args: BridgeBuildArgs,
        }
        for option in [
            ["--sdk-import-path", "example.com/baml_sdk"],
            ["--client-mode", "sync"],
        ] {
            assert!(Cli::try_parse_from([&["build"][..], &option].concat()).is_err());
            let with_language = [&["build", "--language", "go"][..], &option].concat();
            assert!(Cli::try_parse_from(with_language).is_ok());
        }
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
        let manifest = "[package]\nname = \"test\"\n\n[bridge.ts]\nlanguage = \"typescript/node\"\nnaming_convention = \"preserve-case\"\nclient_mode = \"async\"\nmax_typed_union_arity = 3\n";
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
            let client_mode = output_type
                .client_mode_support()
                .default_mode()
                .map(|mode| format!("client_mode = \"{mode}\"\n"))
                .unwrap_or_default();
            let sdk_import_path = if output_type == OutputType::Go {
                "sdk_import_path = \"example.com/test/baml_sdk\"\n"
            } else {
                ""
            };
            format!(
                "[package]\nname = \"test\"\n\n[bridge.client]\nlanguage = \"{output_type}\"\nnaming_convention = \"{convention}\"\n{client_mode}{sdk_import_path}"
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

    #[test]
    fn client_mode_is_validated_for_every_output_type() {
        let manifest = |output_type: OutputType, mode: Option<ClientMode>| {
            let naming_convention = output_type.naming_support().default_convention();
            let client_mode = mode
                .map(|mode| format!("client_mode = \"{mode}\"\n"))
                .unwrap_or_default();
            let sdk_import_path = if output_type == OutputType::Go {
                "sdk_import_path = \"example.com/test/baml_sdk\"\n"
            } else {
                ""
            };
            format!(
                "[package]\nname = \"test\"\n\n[bridge.client]\nlanguage = \"{output_type}\"\nnaming_convention = \"{naming_convention}\"\n{client_mode}{sdk_import_path}"
            )
        };
        for &output_type in OutputType::all() {
            for mode in [None, Some(ClientMode::Async), Some(ClientMode::Sync)] {
                let (generators, diagnostics) =
                    discover_with_manifest(&manifest(output_type, mode));
                match (output_type.client_mode_support(), mode) {
                    (ClientModeSupport::NotApplicable, None) => {
                        assert_eq!(generators.len(), 1, "{output_type}: {diagnostics:?}");
                        assert_eq!(generators[0].client_mode, None);
                        assert!(diagnostics.is_empty(), "{output_type}: {diagnostics:?}");
                    }
                    (ClientModeSupport::NotApplicable, Some(_)) => {
                        assert!(generators.is_empty(), "{output_type}");
                        assert_eq!(diagnostics.len(), 1, "{output_type}: {diagnostics:?}");
                        assert_eq!(
                            diagnostics[0].id,
                            baml_db::baml_compiler_diagnostics::DiagnosticId::InvalidGeneratorPropertyValue
                        );
                        assert_eq!(
                            diagnostics[0].message,
                            format!(
                                "bridge `client` sets `client_mode` on `{output_type}`, which has no async/sync split"
                            )
                        );
                    }
                    (ClientModeSupport::Either { .. }, None) => {
                        assert!(generators.is_empty(), "{output_type}");
                        assert_eq!(diagnostics.len(), 1, "{output_type}: {diagnostics:?}");
                        assert_eq!(
                            diagnostics[0].id,
                            baml_db::baml_compiler_diagnostics::DiagnosticId::MissingGeneratorProperty
                        );
                    }
                    (ClientModeSupport::Either { .. }, Some(mode)) => {
                        assert_eq!(generators.len(), 1, "{output_type}: {diagnostics:?}");
                        assert_eq!(generators[0].client_mode, Some(mode));
                        assert!(diagnostics.is_empty(), "{output_type}: {diagnostics:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn sync_client_mode_generates_unsuffixed_sync_sdks_for_python_ts_and_rust() {
        let project = python_project("unused");
        fs::write(
            project.path().join("baml_src/main.baml"),
            "function Greet(name: string) -> string {\n  \"hi \" + name\n}\n",
        )
        .unwrap();
        fs::write(
            project.path().join("baml.toml"),
            "[package]\nname = \"test_app\"\n\n\
             [bridge.py]\nlanguage = \"python/pydantic\"\nnaming_convention = \"language\"\nclient_mode = \"sync\"\ndestination = \"py\"\n\n\
             [bridge.ts]\nlanguage = \"typescript/node\"\nnaming_convention = \"preserve-case\"\nclient_mode = \"sync\"\ndestination = \"ts\"\n\n\
             [bridge.rs]\nlanguage = \"rust\"\nnaming_convention = \"language\"\nclient_mode = \"sync\"\ndestination = \"rs\"\n",
        )
        .unwrap();

        let result = build_bridges_for_project(project.path()).unwrap();
        assert!(matches!(result, crate::ExitCode::Success));

        let py = fs::read_to_string(project.path().join("py/baml_sdk/__init__.py")).unwrap();
        let pyi = fs::read_to_string(project.path().join("py/baml_sdk/__init__.pyi")).unwrap();
        assert!(
            py.contains("\ndef greet(") && !py.contains("async def greet("),
            "{py}"
        );
        assert!(
            pyi.contains("\ndef greet(") && !pyi.contains("async def greet("),
            "{pyi}"
        );
        assert!(!py.contains("greet_sync"), "{py}");

        let ts = fs::read_to_string(project.path().join("ts/baml_sdk/index.ts")).unwrap();
        assert!(ts.contains("\nexport const Greet = (("), "{ts}");
        assert!(!ts.contains("export const Greet = (async"), "{ts}");
        assert!(!ts.contains("Greet_sync"), "{ts}");

        let rs = fs::read_to_string(project.path().join("rs/baml_sdk/src/lib.rs")).unwrap();
        assert!(rs.contains("pub fn greet("), "{rs}");
        assert!(rs.contains("pub fn greet_with_options("), "{rs}");
        assert!(!rs.contains("pub async fn greet"), "{rs}");
        assert!(!rs.contains("greet_sync"), "{rs}");
    }
}
