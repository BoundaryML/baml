#![allow(clippy::print_stderr)]

use std::{
    collections::HashMap,
    ops::Range,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, anyhow};
use baml_db::{
    FileId, Span,
    baml_compiler_diagnostics::{Diagnostic, DiagnosticId, DiagnosticPhase, Severity, render},
    manifest::BamlToml,
};
use baml_sdkgen_types::{
    ClientMode, ClientModeSupport, GeneratedOutputFile, Generator, NamingConvention, NamingSupport,
    OutputType, SkipWarning, SymbolPool, write_generated_output,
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

struct LanguageBridgeDef {
    name: String,
    output_type: OutputType,
    output_root: PathBuf,
    output_dir: PathBuf,
    package_name: Option<String>,
    naming_convention: NamingConvention,
    /// Required `client_mode` from the bridge section, when applicable to the
    /// target language (`None` for Go).
    client_mode: Option<ClientMode>,
    /// Required for Go so generated packages can import the SDK root and one
    /// another. Other bridges leave this unset.
    sdk_import_path: Option<String>,
    max_typed_union_arity: usize,
}

/// What the generator of a language made.
struct Sdk {
    /// What it calls itself in warnings.
    title: &'static str,
    files: Vec<GeneratedOutputFile>,
    skipped: Vec<SkipWarning>,
    /// Names that are not spelled as in BAML, each as a message.
    renames: Vec<String>,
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
        generator.client_mode = client_mode(output_type, self.client_mode)?;
        generator.sdk_import_path = sdk_import_path(output_type, self.sdk_import_path.as_deref())?;
        if let Some(dest) = &self.destination {
            generator.output_dir = Some(dest.to_string_lossy().into_owned());
        }

        if generator.output_dir.is_none() {
            let client = package_name::relative_directory(None);
            let is_taken = |dir: &Path| {
                let dir = baml_db::canonicalize_lossy(dir);
                taken.iter().any(|output| output.dir == dir)
            };
            let default = package.root.join(&client);
            if is_taken(&default) {
                let first = free_bridge_name(&package.manifest);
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

fn validate_bridge_name(name: &str) -> Result<()> {
    if name.trim().is_empty() {
        crate::usage_bail!("bridge name cannot be empty");
    }
    Ok(())
}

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

fn free_bridge_name(manifest: &BamlToml) -> String {
    (1..)
        .map(|index| format!("client{index}"))
        .find(|name| !manifest.bridge.contains_key(name))
        .expect("bridge index space is unbounded")
}

/// `--client-mode`, or the mode that `language` has without it.
fn client_mode(language: OutputType, given: Option<ClientMode>) -> Result<Option<ClientMode>> {
    match given {
        Some(mode) if !language.client_mode_support().supports(mode) => crate::usage_bail!(
            "`--client-mode` is not supported for `{language}` (no async/sync split)"
        ),
        Some(mode) => Ok(Some(mode)),
        None => Ok(Generator::from(language).client_mode),
    }
}

/// `--sdk-import-path`, which Go needs and no other language has.
fn sdk_import_path(language: OutputType, given: Option<&str>) -> Result<Option<String>> {
    match (language, given) {
        (OutputType::Go, Some(path)) if is_valid_go_import_path(path) => Ok(Some(path.to_string())),
        (OutputType::Go, Some(path)) => crate::usage_bail!("invalid Go SDK import path `{path}`"),
        (OutputType::Go, None) => {
            crate::usage_bail!("the Go bridge requires `--sdk-import-path <MODULE>/baml_sdk`")
        }
        (_, Some(_)) => crate::usage_bail!("`--sdk-import-path` is only valid for the Go bridge"),
        (_, None) => Ok(None),
    }
}

fn add_language_bridge_to_manifest(
    content: &str,
    generator: &Generator,
    explicit_name: Option<&str>,
) -> Result<(String, String)> {
    let manifest = baml_db::manifest::parse(content).context("invalid baml.toml")?;
    let name = match explicit_name {
        Some(name) if manifest.bridge.contains_key(name) => {
            anyhow::bail!("[bridge.{name}] already exists in baml.toml")
        }
        Some(name) => name.to_string(),
        None => free_bridge_name(&manifest),
    };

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
        let (bridges, diagnostics) = self.bridges(&package, &root)?;
        // With a mistake in a bridge nothing is built, and that is what to report.
        if diagnostics.is_empty() {
            self.refuse_shared_outputs(&package, &bridges, &outputs)?;
        }
        reporter.status(
            "Building",
            format!("bridges with CLI version: {}", release_version()),
        );
        let code =
            self.build_package(&package, &root, bridges, &diagnostics, &outputs, &reporter)?;
        Ok(Outcome::new((), code))
    }

    /// The bridges to build for `package`, which is at `root`, each with the
    /// folder it writes to, and what is wrong with the configured ones.
    fn bridges(
        &self,
        package: &Selected,
        root: &Path,
    ) -> Result<(Vec<LanguageBridgeDef>, Vec<Diagnostic>)> {
        if let Some(output_type) = self.language {
            let bridge = self.ad_hoc_language_bridge(output_type, root)?;
            return Ok((vec![bridge], Vec::new()));
        }
        let (mut bridges, diagnostics) = configured_bridges(root, &package.manifest);
        if let Some(destination) = &self.destination {
            if bridges.len() > 1 {
                let names: Vec<_> = bridges
                    .iter()
                    .map(|bridge| format!("`[bridge.{}]`", bridge.name))
                    .collect();
                crate::usage_bail!(
                    "`--destination` is one folder, and `{}` has {} bridges ({}), so each \
                     would replace the one before it. Nothing was generated. Leave it out and set \
                     `destination` in each bridge's section, or build one bridge with `--language`.",
                    package.name,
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

    /// The `outputs` that do not belong to `bridge` of `package`. An ad-hoc
    /// bridge has none of its own.
    fn outputs_of_others<'a>(
        &self,
        package: &Selected,
        bridge: &LanguageBridgeDef,
        outputs: &'a [Output],
    ) -> impl Iterator<Item = &'a Output> {
        outputs.iter().filter(move |output| {
            self.language.is_some()
                || output.package != package.root
                || output.bridge != bridge.name
        })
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
            let Some(other) = self
                .outputs_of_others(package, bridge, outputs)
                .find(|output| output.dir == dir)
            else {
                continue;
            };
            return Err(self.clash(
                package,
                bridge,
                &format!(
                    "and {} both write to `{}`, so one would replace the other",
                    other.label,
                    dir.display()
                ),
            ));
        }
        Ok(())
    }

    /// Refuse to write `sdk` when a file of it is in the folder of another
    /// configured bridge, which is below that of `bridge`.
    fn refuse_files_of_others(
        &self,
        package: &Selected,
        bridge: &LanguageBridgeDef,
        sdk: &Sdk,
        outputs: &[Output],
    ) -> Result<()> {
        let dir = baml_db::canonicalize_lossy(&bridge.output_dir);
        for other in self.outputs_of_others(package, bridge, outputs) {
            let Ok(below) = other.dir.strip_prefix(&dir) else {
                continue;
            };
            let mut files = sdk.files.iter().map(|file| &file.relative_path);
            if !below.as_os_str().is_empty()
                && let Some(file) = files.find(|file| file.starts_with(below))
            {
                let what = format!(
                    "would write `{}`, which is in the folder of {}",
                    dir.join(file).display(),
                    other.label
                );
                return Err(self.clash(package, bridge, &what));
            }
        }
        Ok(())
    }

    fn clash(&self, package: &Selected, bridge: &LanguageBridgeDef, what: &str) -> anyhow::Error {
        let label = match self.language {
            Some(language) => format!("`--language {language}`"),
            None => bridge_label(&bridge.name, package),
        };
        let fix = if self.language.is_some() || self.destination.is_some() {
            "Pass another `--destination`."
        } else {
            "Give one of them another `destination` or `package_name`."
        };
        anyhow!("{label} {what}. Nothing was generated. {fix}")
    }

    fn build_package(
        &self,
        selected: &Selected,
        from: &Path,
        language_bridges: Vec<LanguageBridgeDef>,
        bridge_diags: &[Diagnostic],
        outputs: &[Output],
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
        let (mut db, package) = (session.db, session.package);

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

        let toml_path = from.join("baml.toml");
        if !bridge_diags.is_empty() {
            let config = crate::output::diagnostic_render_config([toml_path.as_path()]);
            let text = selected.text.clone().unwrap_or_default();
            let sources = HashMap::from([(manifest_file_id(), text)]);
            let file_paths = HashMap::from([(manifest_file_id(), toml_path.clone())]);
            let rendered = render::render_diagnostics(bridge_diags, &sources, &file_paths, &config);
            eprintln!("{rendered}");
            crate::reporter::print_error(format_args!(
                "nothing was generated for `{}`: fix the bridges in `{}`",
                selected.name,
                toml_path.display()
            ));
            return Ok(ExitCode::Failure);
        }
        if language_bridges.is_empty() {
            crate::reporter::print_error("no `[bridge.<name>]` sections found in baml.toml");
            eprintln!(
                r#"
add a bridge section to `baml.toml`, for example:

  [bridge.my_client]
  language = "python/pydantic"
  destination = "../python"
  naming_convention = "preserve-case"
  client_mode = "async""#
            );
            return Ok(ExitCode::Failure);
        }

        let total_files = self.build_sdks(
            &mut db,
            package,
            selected,
            &language_bridges,
            outputs,
            reporter,
        )?;

        reporter.finish("Finished", format!("generated {total_files} file(s)"));
        Ok(ExitCode::Success)
    }

    fn ad_hoc_language_bridge(
        &self,
        output_type: OutputType,
        project_root: &Path,
    ) -> Result<LanguageBridgeDef> {
        let sdk_import_path = sdk_import_path(output_type, self.sdk_import_path.as_deref())?;
        let client_mode = client_mode(output_type, self.client_mode)?;
        let output_root = match &self.destination {
            Some(destination) => absolute_destination(destination)?,
            None => project_root.to_path_buf(),
        };
        let output_dir = output_root.join(package_name::relative_directory(None));
        Ok(LanguageBridgeDef {
            name: output_type.to_string(),
            output_type,
            output_root,
            output_dir,
            package_name: None,
            naming_convention: Generator::from(output_type).naming_convention,
            client_mode,
            sdk_import_path,
            max_typed_union_arity: sdkgen_go::DEFAULT_NATIVE_MAX_TYPED_UNION_ARITY,
        })
    }

    /// Writes the SDK of each bridge. Returns how many files it wrote.
    fn build_sdks(
        &self,
        db: &mut baml_db::ProjectDatabase,
        package: baml_db::SourceRoot,
        selected: &Selected,
        bridges: &[LanguageBridgeDef],
        outputs: &[Output],
        reporter: &Reporter,
    ) -> Result<usize> {
        let toml_path = selected.root.join("baml.toml");
        let text = selected
            .text
            .as_deref()
            .with_context(|| format!("failed to read {}", toml_path.display()))?;
        let embedded_manifest = embedded_manifest(&toml_path, text, &self.telemetry)?;
        let pkg_name = &selected.name;

        db.exclude_tests(package);
        baml_db::prime_file_indexes_parallel(db);
        let pool = crate::sdk_pool::symbol_pool(db, package)?;
        let source_root = baml_db::project_source_root(db.root_directory(package));
        let sources = package
            .files(db)
            .iter()
            .map(|file| {
                let path = db.file_location(*file);
                let relative = path.strip_prefix(&source_root).with_context(|| {
                    format!(
                        "BAML source {} is outside {}",
                        path.display(),
                        source_root.display()
                    )
                })?;
                Ok((relative.to_path_buf(), file.written_text(db).to_string()))
            })
            .collect::<Result<Vec<_>>>()?;

        for bridge in bridges {
            if bridge.package_name.is_some() {
                package_name::ensure_claimable(&bridge.name, &bridge.output_dir)?;
            }
        }

        let mut sdks = Vec::new();
        for bridge in bridges {
            reporter.spin("Generating", &bridge.name);
            let sdk = bridge.generate(&pool, pkg_name, &sources, &embedded_manifest)?;
            self.refuse_files_of_others(selected, bridge, &sdk, outputs)?;
            sdks.push(sdk);
        }

        let in_use: Vec<PathBuf> = outputs.iter().map(|output| output.dir.clone()).collect();
        let mut total_files = 0;
        for (bridge, sdk) in bridges.iter().zip(sdks) {
            let output_dir = &bridge.output_dir;
            report_skipped(reporter, sdk.title, &sdk.skipped, self.show_all_skips);
            let report = write_generated_output(output_dir, sdk.files).with_context(|| {
                format!(
                    "failed to install generated output in {}",
                    output_dir.display()
                )
            })?;
            let count = report.written_files.len();
            reporter.status(
                "Generated",
                generated_status(&bridge.name, count, sdk.renames.len(), output_dir),
            );
            for rename in sdk.renames {
                reporter.status("Renamed", rename);
            }
            if self.destination.is_none()
                && bridge.package_name.is_some()
                && let Some(previous) =
                    package_name::superseded_default_output(&bridge.output_root, &in_use)
            {
                reporter.warning(format!(
                    "bridge `{}` now writes to {}; the earlier output in {} is no longer \
                     updated and can be deleted",
                    bridge.name,
                    output_dir.display(),
                    previous.display()
                ));
            }
            total_files += count;
        }

        if !self.sdk_only {
            let target_triple = crate::native_link::host_target_triple();
            let libraries: Vec<PathBuf> = bridges
                .iter()
                .map(|bridge| (bridge.output_dir).join(bridge.library(pkg_name, &target_triple)))
                .collect();
            build_and_install_native_shared_libraries(
                db,
                package,
                pkg_name,
                &target_triple,
                &libraries,
                reporter,
            )?;
            total_files += libraries.len();
        }
        Ok(total_files)
    }
}

impl LanguageBridgeDef {
    fn generate(
        &self,
        pool: &SymbolPool,
        pkg_name: &str,
        sources: &[(PathBuf, String)],
        embedded_manifest: &str,
    ) -> Result<Sdk> {
        let naming_convention = self.naming_convention;
        let client_mode = || {
            self.client_mode
                .expect("a validated bridge has a client_mode where its language does")
        };
        let library = self.library_stem(pkg_name);
        Ok(match self.output_type {
            OutputType::PythonPydantic | OutputType::PythonPydanticV1 => {
                let sdk = sdkgen_python_pydantic2::generate_native_with_lib_stem(
                    pool,
                    sources,
                    naming_convention,
                    client_mode(),
                    Some(&library),
                );
                let renames = sdk.renames.iter().map(|rename| {
                    format!(
                        "{} `{}`: `{}` → `{}` ({})",
                        rename.kind, rename.fqn, rename.original, rename.generated, rename.reason
                    )
                });
                Sdk {
                    title: "Python (native)",
                    renames: renames.collect(),
                    files: output_files(sdk.files, String::into_bytes),
                    skipped: sdk.skipped,
                }
            }
            OutputType::TypescriptNode => {
                let sdk =
                    sdkgen_typescript_shared::sdkgen_typescript::generate_native_with_lib_stem(
                        pool,
                        naming_convention,
                        client_mode(),
                        Some(&library),
                    );
                Sdk {
                    title: "TypeScript (native)",
                    files: output_files(sdk.files, String::into_bytes),
                    skipped: sdk.skipped,
                    renames: Vec::new(),
                }
            }
            OutputType::Rust => {
                let sdk = sdkgen_rust::to_source_code_for_backend(
                    pool,
                    &[],
                    Some(embedded_manifest),
                    &sdkgen_rust::RustGenOptions {
                        naming_convention,
                        client_mode: client_mode(),
                        package_name: library.clone(),
                        lib_name: library,
                        runtime_dep: format!("\"={}\"", baml_version::CANONICAL_VERSION),
                        manifest_extra: None,
                        edition: "2024".to_string(),
                    },
                    baml_sdkgen_types::Backend::Native,
                );
                let renames = sdk.renames.iter().map(|rename| {
                    format!(
                        "function `{}`: `{}` → `{}` ({})",
                        rename.fqn, rename.original, rename.generated, rename.reason
                    )
                });
                Sdk {
                    title: "Rust",
                    renames: renames.collect(),
                    files: output_files(sdk.files, sdkgen_rust::FileContent::into_bytes),
                    skipped: sdk.warnings,
                }
            }
            OutputType::Go => {
                let sdk = sdkgen_go::try_to_source_code(
                    pool,
                    &sdkgen_go::GoGenOptions {
                        naming_convention,
                        sdk_import_path: self
                            .sdk_import_path
                            .as_deref()
                            .expect("validated Go bridge must have sdk_import_path"),
                        package_name: self
                            .package_name
                            .as_deref()
                            .unwrap_or(sdkgen_go::DEFAULT_PACKAGE_NAME),
                        max_typed_union_arity: self.max_typed_union_arity,
                    },
                    Some(&library),
                )
                .map_err(|error| anyhow!("failed to generate Go SDK: {error}"))?;
                Sdk {
                    title: "Go",
                    files: output_files(sdk.files, String::into_bytes),
                    skipped: sdk.warnings,
                    renames: Vec::new(),
                }
            }
        })
    }

    /// What the SDK calls the shared library that it loads. It has the names of
    /// the package and the bridge, so several SDKs in one program never share a
    /// library.
    fn library_stem(&self, pkg_name: &str) -> String {
        if self.output_type == OutputType::Rust {
            let name = self.package_name.as_deref();
            return name.unwrap_or(sdkgen_rust::DEFAULT_LIB_NAME).to_string();
        }
        let mut stem = sanitize_lib_stem(pkg_name);
        if let Some(name) = &self.package_name {
            stem = format!("{stem}_{}", sanitize_lib_stem(name));
        }
        if self.output_type == OutputType::Go {
            stem
        } else {
            format!("baml_{stem}")
        }
    }

    /// The file name of that library, as the SDK looks for it.
    fn library(&self, pkg_name: &str, target_triple: &str) -> String {
        let stem = self.library_stem(pkg_name);
        let is_windows = crate::native_link::is_windows_msvc(target_triple);
        let extension = if target_triple.contains("apple-darwin") {
            "dylib"
        } else if is_windows {
            "dll"
        } else {
            "so"
        };
        let prefix = match self.output_type {
            OutputType::Go => "lib",
            OutputType::Rust if !is_windows => "lib",
            _ => "",
        };
        format!("{prefix}{stem}.{extension}")
    }
}

fn output_files<T>(
    files: HashMap<PathBuf, T>,
    into_bytes: fn(T) -> Vec<u8>,
) -> Vec<GeneratedOutputFile> {
    files
        .into_iter()
        .map(|(path, contents)| GeneratedOutputFile::new(path, into_bytes(contents)))
        .collect()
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

struct Output {
    package: PathBuf,
    bridge: String,
    label: String,
    dir: PathBuf,
}

/// The `destination` of a bridge of the package at `root`, and the folder in it
/// that the SDK is in. It has these also when something else in its section is
/// wrong, so the SDK that is already there is not replaced.
fn output_folder(root: &Path, entry: &baml_db::manifest::BridgeManifest) -> (PathBuf, PathBuf) {
    let destination = root.join(entry.destination.as_deref().unwrap_or("."));
    let name = entry
        .package_name
        .as_ref()
        .map(|name| name.get_ref().as_str());
    let folder = destination.join(package_name::relative_directory(name));
    (destination, folder)
}

fn outputs_of(packages: &[Selected]) -> Vec<Output> {
    packages
        .iter()
        .flat_map(|package| {
            (package.manifest.bridge.iter()).map(|(name, entry)| {
                let (_, dir) = output_folder(&package.root, entry.get_ref());
                Output {
                    package: package.root.clone(),
                    label: bridge_label(name, package),
                    dir: baml_db::canonicalize_lossy(&dir),
                    bridge: name.clone(),
                }
            })
        })
        .collect()
}

fn bridge_label(bridge: &str, package: &Selected) -> String {
    format!("`[bridge.{bridge}]` of `{}`", package.name)
}

/// `--destination`, which is relative to where the command runs.
fn absolute_destination(requested: &Path) -> Result<PathBuf> {
    Ok(std::env::current_dir()
        .context("failed to resolve the current directory for bridge output")?
        .join(requested))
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

/// The `baml.toml` at `path`, whose text is `text`, with what the SDK needs to know
/// about this build in a table of its own.
fn embedded_manifest(
    path: &Path,
    text: &str,
    flags: &crate::embed_telemetry::EmbedTelemetryArgs,
) -> Result<String> {
    let manifest: toml::Value =
        toml::from_str(text).with_context(|| format!("failed to parse {}", path.display()))?;
    if manifest.get("__baml_codegen").is_some() {
        anyhow::bail!(
            "{} uses reserved table `[__baml_codegen]`; remove it because `baml bridge build` owns generated-bytecode metadata.",
            path.display()
        );
    }
    let kind = btel_settings::artifact::ArtifactKind::Bridge;
    let mut telemetry = btel_settings::artifact::ArtifactTelemetry::from_manifest(&manifest, kind)?;
    flags.apply(&mut telemetry, &manifest, kind)?;

    let version = toml::Value::String(baml_version::CANONICAL_VERSION.to_owned());
    let toolchain = toml::Table::from_iter([("version".to_owned(), version)]);
    let metadata = toml::Table::from_iter([
        ("metadata_version".to_owned(), toml::Value::Integer(1)),
        ("toolchain".to_owned(), toolchain.into()),
        ("telemetry".to_owned(), toml::Value::try_from(telemetry)?),
    ]);
    let owned = toml::Table::from_iter([("__baml_codegen".to_owned(), metadata.into())]);
    let newline = if text.ends_with('\n') { "" } else { "\n" };
    Ok(format!("{text}{newline}\n{}", toml::to_string(&owned)?))
}

/// `baml.toml`, in the diagnostics about it.
fn manifest_file_id() -> FileId {
    FileId::new(0x0FFF_FFFF)
}

/// The mistakes in one `[bridge.<name>]`.
struct BridgeDiags<'a> {
    bridge: &'a str,
    /// The section.
    section: Range<usize>,
    diags: &'a mut Vec<Diagnostic>,
}

impl BridgeDiags<'_> {
    fn report(
        &mut self,
        id: DiagnosticId,
        at: Range<usize>,
        message: String,
        label: impl Into<String>,
    ) {
        let span = Span {
            file_id: manifest_file_id(),
            range: to_text_range(at),
        };
        self.diags.push(
            Diagnostic::error(id, message)
                .with_primary(span, label.into())
                .with_phase(DiagnosticPhase::Validation),
        );
    }

    fn missing(&mut self, message: String, label: &str) {
        let section = self.section.clone();
        self.report(
            DiagnosticId::MissingGeneratorProperty,
            section,
            message,
            label,
        );
    }

    fn invalid(&mut self, at: Range<usize>, message: String, label: impl Into<String>) {
        self.report(
            DiagnosticId::InvalidGeneratorPropertyValue,
            at,
            message,
            label,
        );
    }

    /// The value of a property that every bridge like this one has.
    fn required<T>(
        &mut self,
        property: &str,
        value: Option<&Spanned<String>>,
        expected: &str,
        missing: &str,
        parse: impl Fn(&str) -> Option<T>,
    ) -> Option<T> {
        let bridge = self.bridge;
        let Some(value) = value else {
            self.missing(
                format!(
                    "bridge `{bridge}` is missing required property `{property}` (expected \
                     {expected})"
                ),
                missing,
            );
            return None;
        };
        let parsed = parse(value.get_ref());
        if parsed.is_none() {
            self.invalid(
                value.span(),
                format!(
                    "invalid value `{}` for `{property}` on bridge `{bridge}` (expected {expected})",
                    value.get_ref()
                ),
                "invalid value",
            );
        }
        parsed
    }

    fn go_import_path(&mut self, value: Option<&Spanned<String>>) -> Option<String> {
        let bridge = self.bridge;
        let Some(value) = value else {
            self.missing(
                format!(
                    "Go bridge `{bridge}` is missing required property `sdk_import_path` (for \
                     example `example.com/project/baml_sdk`)"
                ),
                "missing Go SDK import path",
            );
            return None;
        };
        let path = value.get_ref();
        if !is_valid_go_import_path(path) {
            self.invalid(
                value.span(),
                format!("invalid `sdk_import_path` `{path}` on Go bridge `{bridge}`"),
                "expected slash-delimited non-empty segments without whitespace, backslashes, `.` or `..`",
            );
            return None;
        }
        Some(path.clone())
    }
}

/// The `[bridge.<name>]` sections in the manifest of the package at `root` that
/// can be built, and the mistakes in the others.
fn configured_bridges(
    root: &Path,
    manifest: &BamlToml,
) -> (Vec<LanguageBridgeDef>, Vec<Diagnostic>) {
    let mut bridges = Vec::new();
    let mut diags = Vec::new();
    for (name, spanned) in &manifest.bridge {
        let mut diags = BridgeDiags {
            bridge: name,
            section: spanned.span(),
            diags: &mut diags,
        };
        bridges.extend(configured_bridge(root, spanned.get_ref(), &mut diags));
    }
    (bridges, diags)
}

fn configured_bridge(
    root: &Path,
    entry: &baml_db::manifest::BridgeManifest,
    diags: &mut BridgeDiags<'_>,
) -> Option<LanguageBridgeDef> {
    let name = diags.bridge;
    let languages: Vec<_> = all_language_names()
        .iter()
        .map(|language| format!("\"{language}\""))
        .collect();
    let output_type = diags.required(
        "language",
        entry.language.as_ref(),
        &format!("one of: {}", languages.join(", ")),
        "missing `language`",
        |value| parse_bridge_language(value).ok(),
    );
    let naming_convention = diags.required(
        "naming_convention",
        entry.naming_convention.as_ref(),
        r#""preserve-case" or "language""#,
        "missing required property",
        |value| value.parse::<NamingConvention>().ok(),
    );
    // What the other properties can be depends on the language.
    let output_type = output_type?;
    let is_go = output_type == OutputType::Go;

    // `None` is a mistake, here and in `package_name`.
    let client_mode = match (output_type.client_mode_support(), &entry.client_mode) {
        (ClientModeSupport::NotApplicable, None) => Some(None),
        (ClientModeSupport::NotApplicable, Some(value)) => {
            diags.invalid(
                value.span(),
                format!(
                    "bridge `{name}` sets `client_mode` on `{output_type}`, which has no async/sync split"
                ),
                format!("remove `client_mode` for `{output_type}`"),
            );
            None
        }
        (ClientModeSupport::Either { .. }, value) => diags
            .required(
                "client_mode",
                value.as_ref(),
                r#""async" or "sync""#,
                "missing required property",
                |value| value.parse::<ClientMode>().ok(),
            )
            .map(Some),
    };
    let sdk_import_path = is_go
        .then(|| diags.go_import_path(entry.sdk_import_path.as_ref()))
        .flatten();
    let mut max_typed_union_arity = sdkgen_go::DEFAULT_NATIVE_MAX_TYPED_UNION_ARITY;
    if let Some(value) = &entry.max_typed_union_arity {
        match usize::try_from(*value.get_ref()) {
            Ok(arity) if is_go => max_typed_union_arity = arity,
            Err(_) if is_go => diags.invalid(
                value.span(),
                format!(
                    "Go bridge `{name}` requires `max_typed_union_arity` to be zero or greater"
                ),
                "negative union threshold",
            ),
            _ => diags.invalid(
                value.span(),
                format!(
                    "bridge `{name}` sets Go-only property `max_typed_union_arity` on a non-Go target"
                ),
                "remove this Go-only property",
            ),
        }
    }
    let package_name = match &entry.package_name {
        None => Some(None),
        Some(value) => match package_name::validate(output_type, value.get_ref()) {
            Ok(()) => Some(Some(value.get_ref().clone())),
            Err(expected) => {
                diags.invalid(
                    value.span(),
                    format!(
                        "invalid `package_name` `{}` on bridge `{name}`",
                        value.get_ref()
                    ),
                    expected,
                );
                None
            }
        },
    };
    let (naming_convention, client_mode, package_name) =
        (naming_convention?, client_mode?, package_name?);

    if let NamingSupport::Only(required) = output_type.naming_support()
        && naming_convention != required
    {
        let value = entry.naming_convention.as_ref();
        let at = value.map_or(diags.section.clone(), Spanned::span);
        diags.invalid(
            at,
            format!(
                "bridge `{name}` with `language = \"{output_type}\"` requires `naming_convention = \"{required}\"`"
            ),
            format!("use `{required}` for `{output_type}`"),
        );
        return None;
    }
    if is_go {
        let import_path = sdk_import_path.as_deref()?;
        if let (Some(package_name), Some(value)) = (&package_name, &entry.sdk_import_path)
            && !go_import_path_names_package(import_path, package_name)
        {
            let expected = match import_path.rsplit_once('/') {
                Some((prefix, _)) => format!("{prefix}/{package_name}"),
                None => format!("example.com/{package_name}"),
            };
            diags.invalid(
                value.span(),
                format!(
                    "Go bridge `{name}` sets `package_name = \"{package_name}\"`, so the last \
                     segment of `sdk_import_path` must be `{package_name}`, e.g. `{expected}`"
                ),
                format!("expected `{expected}`"),
            );
            return None;
        }
    }

    let (output_root, output_dir) = output_folder(root, entry);
    Some(LanguageBridgeDef {
        name: name.to_string(),
        output_type,
        output_root,
        output_dir,
        package_name,
        naming_convention,
        client_mode,
        sdk_import_path,
        max_typed_union_arity,
    })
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

fn to_text_range(span: Range<usize>) -> TextRange {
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
        add_language_bridge_to_manifest, configured_bridges, embedded_manifest, generated_status,
        is_valid_go_import_path, parse_bridge_language,
    };
    use crate::output::CommandContext;

    #[test]
    fn generated_status_counts_files_and_renames() {
        assert_eq!(
            generated_status("py", 4, 1, Path::new("generated")),
            "py (4 file(s), 1 identifier rename → generated)"
        );
    }

    fn discover_bridges(root: &Path) -> (Vec<LanguageBridgeDef>, Vec<Diagnostic>) {
        let text = fs::read_to_string(root.join("baml.toml")).unwrap();
        configured_bridges(root, &baml_db::manifest::parse(&text).unwrap())
    }

    fn build_embedded_baml_toml(root: &Path) -> anyhow::Result<String> {
        let path = root.join("baml.toml");
        embedded_manifest(
            &path,
            &fs::read_to_string(&path).unwrap(),
            &crate::embed_telemetry::EmbedTelemetryArgs::default(),
        )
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

        // Nor one that has a mistake by now.
        let broken = TWO_BRIDGES.replacen("client_mode = \"async\"\n", "", 1);
        fs::write(project.path().join("baml.toml"), broken).unwrap();
        let error = refused(project.path(), ad_hoc(None));
        assert!(error.contains("`[bridge.py]` of `test_app`"), "{error}");

        let elsewhere = project.path().join("elsewhere");
        ad_hoc(Some(elsewhere.clone()))
            .run(&CommandContext::for_test(Some(project.path())))
            .unwrap();
        assert!(elsewhere.join("baml_sdk/index.ts").is_file());
    }

    /// Every Python SDK has a module `experimental`.
    #[test]
    fn a_bridge_does_not_write_into_the_folder_of_one_below_it() {
        let project = python_project("baml_sdk.experimental");
        build_bridges_for_project(project.path()).unwrap();
        let ad_hoc = BridgeBuildArgs {
            language: Some(OutputType::PythonPydantic),
            destination: Some(project.path().join("out")),
            ..Default::default()
        };
        let error = refused(project.path(), ad_hoc.clone());
        assert!(error.contains("folder of `[bridge.py]`"), "{error}");
        assert!(!project.path().join("out/baml_sdk/__init__.py").exists());

        // Without a file in common, both can be there.
        fs::write(
            project.path().join("baml.toml"),
            python_manifest("baml_sdk.mine"),
        )
        .unwrap();
        build_bridges_for_project(project.path()).unwrap();
        BridgeBuildArgs {
            sdk_only: true,
            ..ad_hoc
        }
        .run(&CommandContext::for_test(Some(project.path())))
        .unwrap();
        for folder in ["out/baml_sdk", "out/baml_sdk/mine"] {
            let entry = project.path().join(folder).join("__init__.py");
            assert!(entry.is_file(), "{folder}");
        }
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

    #[test]
    fn a_destination_override_can_be_above_the_folder_the_bridge_has() {
        let project = python_project("baml_sdk.experimental");
        let folder = project.path().join("out/baml_sdk");
        BridgeBuildArgs {
            destination: Some(folder.clone()),
            sdk_only: true,
            ..Default::default()
        }
        .run(&CommandContext::for_test(Some(project.path())))
        .unwrap();
        assert!(folder.join("experimental/__init__.py").is_file());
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
