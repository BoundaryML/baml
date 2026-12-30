//! `baml mir`: print the MIR of a project, a file, a package or a snippet.
//!
//! At `O0` it prints each package as it is lowered. At `O1` and `O2` it prints
//! the linked program after the optimizer, the code a build compiles: the
//! optimizer runs on whole programs, never on one package.
//!
//! A debugging aid for compiler work, hidden from `--help`. Its text is not a
//! stable format: it changes whenever MIR or its printer does.

use std::{
    collections::BTreeMap,
    convert::Infallible,
    fmt::Write as _,
    ops::ControlFlow,
    path::{Path, PathBuf},
};

use anyhow::Result;
use baml_bcu::{
    FuncId, LocalFunc,
    mir::{SyntheticKind, visit::MirVisitor},
};
use baml_db::{
    CheckedWorld, LinkedNames, ProjectDatabase, ProjectDiagnostics, SourceRoot, SourceRootKind,
    baml_compiler2_hir::{contributions::Definition, loc::DeclRef, package::world_roots},
    baml_compiler2_hir_ty::render::Viewpoint,
    baml_compiler2_mir::{
        BcuLookup, BcuResolver, BinOp, CellId, Constant, FuncKey, InlineCallee, IntrinsicOp,
        MirFunction, MirFunctionBody, MirFunctionKind, Operand, OptLevel, Place, Rule, RuntimeTy,
        Rvalue, StatementKind, Subject, Terminator, Violation, count_violations,
        definition_display_name, lower_package, pretty::display_function,
    },
};
use baml_mir_linker::LinkedMirProgram;
use clap::{Args, ValueEnum};

use crate::{
    ExitCode,
    output::{Command, CommandContext, Outcome, Report, Style},
};

/// Print the MIR of BAML code.
#[derive(Args, Debug)]
#[command(after_long_help = "\
The output is a debugging aid, not a stable format.

O0 is each package as it is lowered. O1 and O2 are the linked program after
the optimizer, the code a build compiles, and include the functions a build
leaves out because nothing reaches them.

Examples:
  Print the MIR of one file:
    baml mir probe.baml --opt O0

  Print one standard library function:
    baml mir --package baml --function Array.push

  Count MIR constructs over every package:
    baml mir --all-packages --stats --opt O0

  Count the sites that break each MIR contract rule:
    baml mir --all-packages --verify --opt O0")]
pub struct MirArgs {
    /// A project directory or one `.baml` file. Defaults to the nearest project.
    #[arg(value_name = "PATH")]
    pub path: Option<PathBuf>,

    /// A snippet instead of a path, wrapped the way `baml run -e` wraps one.
    #[arg(short = 'e', long = "expression", allow_hyphen_values = true)]
    pub expression: Option<String>,

    /// Only these functions and globals: a qualified name, or a suffix of one.
    #[arg(long = "function", value_name = "NAME")]
    pub functions: Vec<String>,

    /// Only this package; `baml` for the standard library's core.
    #[arg(long, value_name = "NAME", conflicts_with = "all_packages")]
    pub package: Option<String>,

    /// Every package of the program, the standard library included.
    #[arg(long)]
    pub all_packages: bool,

    /// The optimization level.
    #[arg(long, value_enum, default_value_t = MirOpt::O2)]
    pub opt: MirOpt,

    /// Print counts of MIR constructs instead of bodies.
    #[arg(long)]
    pub stats: bool,

    /// Run the MIR verifier and print, per rule, how many sites break it
    /// (and which, unless a whole standard library package is counted).
    #[arg(long, conflicts_with = "stats")]
    pub verify: bool,

    /// With `--verify`, also list every site a rule cannot judge.
    #[arg(long, requires = "verify")]
    pub unjudged: bool,
}

#[derive(ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum MirOpt {
    #[value(name = "O0")]
    O0,
    #[value(name = "O1")]
    O1,
    #[value(name = "O2")]
    O2,
}

impl From<MirOpt> for OptLevel {
    fn from(opt: MirOpt) -> Self {
        match opt {
            MirOpt::O0 => OptLevel::Zero,
            MirOpt::O1 => OptLevel::One,
            MirOpt::O2 => OptLevel::Two,
        }
    }
}

/// What a run of the command produced.
enum Dump {
    /// The source has errors: their rendering, for stderr.
    Refused(String),
    /// The MIR text, and one message per body lowering failed on.
    Printed {
        text: String,
        compiler_bugs: Vec<String>,
    },
}

/// The printed MIR or counts. JSON is the text as one string.
#[derive(Debug, serde::Serialize)]
#[serde(transparent)]
pub(crate) struct MirText(String);

impl Report for MirText {
    fn text(&self, out: &mut dyn std::io::Write, _style: &Style) -> std::io::Result<()> {
        out.write_all(self.0.as_bytes())
    }

    fn is_silent(&self) -> bool {
        self.0.is_empty()
    }
}

impl Command for MirArgs {
    type Output = MirText;

    fn run(&self, cx: &CommandContext) -> Result<Outcome<MirText>> {
        #[expect(
            clippy::print_stderr,
            reason = "diagnostics and compiler bugs are the command's error output"
        )]
        match self.dump(cx.project_dir.as_deref())? {
            Dump::Refused(diagnostics) => {
                eprintln!("{diagnostics}");
                Ok(Outcome::new(MirText(String::new()), ExitCode::Failure))
            }
            Dump::Printed {
                text,
                compiler_bugs,
            } => {
                for bug in &compiler_bugs {
                    eprintln!("{bug}");
                }
                let status = if compiler_bugs.is_empty() {
                    ExitCode::Success
                } else {
                    ExitCode::Failure
                };
                Ok(Outcome::new(MirText(text), status))
            }
        }
    }
}

impl MirArgs {
    fn dump(&self, project_dir: Option<&Path>) -> Result<Dump> {
        // Wrong MIR is what this is most needed for.
        baml_env::set_unsafe_compilation();
        let (db, package) = self.load(project_dir)?;
        let diagnostics = ProjectDiagnostics::collect(&db);
        let world = match CheckedWorld::check(&diagnostics, package) {
            Ok(world) => world,
            Err(refused) => {
                return Ok(Dump::Refused(
                    crate::check_command::render_project_diagnostics(&db, refused.errors()),
                ));
            }
        };

        let roots = self.roots(&db, package)?;
        let mut printer = Printer {
            db: &db,
            text: String::new(),
            compiler_bugs: Vec::new(),
            stats: self.stats.then(Stats::default),
            verification: self.verify.then(Verification::default),
            matched: 0,
        };
        let program = match OptLevel::from(self.opt) {
            OptLevel::Zero => None,
            opt @ (OptLevel::One | OptLevel::Two) => Some(printer.link(&world, package, opt)),
        };
        let names = match &program {
            Some(Some(program)) => Some(LinkedNames::new(&db, package, program)?),
            Some(None) | None => None,
        };
        for &root in &roots {
            if roots.len() > 1 && !self.stats && !self.verify {
                let _ = writeln!(
                    printer.text,
                    "// package {}\n",
                    Viewpoint::canonical(&db).display_package(root)
                );
            }
            match (&program, &names) {
                (None, _) => printer.package(root, &|name| self.selects(name)),
                (Some(Some(program)), Some(names)) => {
                    printer.linked_package(program, names, root, &|name| self.selects(name));
                }
                // Not linked, which is reported.
                (Some(_), _) => {}
            }
        }
        if !self.functions.is_empty() && printer.matched == 0 && printer.compiler_bugs.is_empty() {
            crate::usage_bail!(
                "no function or global matches {}",
                self.functions.join(", ")
            );
        }
        let Printer {
            mut text,
            compiler_bugs,
            stats,
            verification,
            ..
        } = printer;
        if let Some(stats) = stats {
            text = stats.render();
        }
        if let Some(verification) = verification {
            // A whole standard library package breaks rules at thousands
            // of sites; its counts are the point there, not the list.
            let whole_standard_library = self.functions.is_empty()
                && roots
                    .iter()
                    .any(|root| root.kind(&db) == SourceRootKind::Stdlib);
            text = verification.render(!whole_standard_library || self.unjudged, self.unjudged);
        }
        Ok(Dump::Printed {
            text,
            compiler_bugs,
        })
    }

    /// The database and the package the command is about, loaded the way
    /// `run` loads a project, a standalone file or an `-e` expression.
    fn load(&self, project_dir: Option<&Path>) -> Result<(ProjectDatabase, SourceRoot)> {
        if self.path.is_some() && project_dir.is_some() {
            crate::usage_bail!("`PATH` and `--project-dir` both name the sources; pass one.");
        }
        let file = self
            .path
            .as_deref()
            // A directory is a project whatever it is named; a missing
            // `.baml` path is reported as a missing file.
            .filter(|path| {
                path.is_file()
                    || (!path.is_dir() && path.extension().is_some_and(|ext| ext == "baml"))
            });
        let project_dir = match file {
            Some(_) => None,
            None => self.path.as_deref().or(project_dir),
        };
        if let Some(source) = &self.expression {
            let body = crate::run_command::load_expression_source(source)?;
            let loaded = crate::run_command::expression_db(file, project_dir, &body)?;
            return Ok((loaded.db, loaded.package));
        }
        if let Some(file) = file {
            let source = crate::run_command::load_standalone_source(file)?;
            return Ok((source.db, source.package));
        }
        // Outside any project the standard library is still a program to
        // print with `--package` or `--all-packages`.
        let project =
            crate::project_session::ProjectSession::open_lenient(project_dir, None, "baml mir")?;
        if project.resolved.package.files.is_empty() && self.package.is_none() && !self.all_packages
        {
            anyhow::bail!("no `.baml` files found in {}", project.root().display());
        }
        Ok((project.db, project.package))
    }

    /// The packages to print, in the program's own order.
    fn roots(&self, db: &ProjectDatabase, package: SourceRoot) -> Result<Vec<SourceRoot>> {
        let world = world_roots(db, package);
        if self.all_packages {
            return Ok(world.clone());
        }
        let Some(name) = &self.package else {
            return Ok(vec![package]);
        };
        let viewpoint = Viewpoint::canonical(db);
        let chosen: Vec<SourceRoot> = world
            .iter()
            .copied()
            .filter(|&root| viewpoint.display_package(root) == name.as_str())
            .collect();
        if chosen.is_empty() {
            let names: Vec<_> = world
                .iter()
                .map(|&root| viewpoint.display_package(root).into_owned())
                .collect();
            crate::usage_bail!(
                "no package named `{name}`; the program's packages are {}",
                names.join(", ")
            );
        }
        // A display label does not identify a package: two may share one.
        if chosen.len() > 1 {
            crate::usage_bail!(
                "{} packages are named `{name}`; `--package` cannot tell them apart",
                chosen.len()
            );
        }
        Ok(chosen)
    }

    /// Whether `--function` lets the item named `name` through.
    fn selects(&self, name: &str) -> bool {
        self.functions.is_empty()
            || self.functions.iter().any(|wanted| {
                name == wanted
                    || name
                        .strip_suffix(wanted.as_str())
                        .is_some_and(|prefix| prefix.ends_with('.'))
            })
    }
}

struct Printer<'a> {
    db: &'a ProjectDatabase,
    text: String,
    compiler_bugs: Vec<String>,
    stats: Option<Stats>,
    verification: Option<Verification>,
    matched: usize,
}

impl Printer<'_> {
    /// Prints `root`'s package as it is lowered.
    fn package(&mut self, root: SourceRoot, selects: &dyn Fn(&str) -> bool) {
        let db = self.db;
        let what = || {
            let viewpoint = Viewpoint::canonical(db);
            format!("lowering `{}` to MIR", viewpoint.display_package(root))
        };
        let lowered = caught(|| {
            lower_package(db, root, OptLevel::Zero)
                .as_ref()
                .cloned()
                .map_err(|error| error.to_string())
        });
        let module = match lowered {
            Ok(module) => module,
            Err(message) => return self.report(&what(), &message),
        };
        match BcuResolver::new(db, root, &module) {
            Ok(resolver) => self.functions(&resolver, module.funcs.iter_locals(), selects),
            Err(error) => self.report(&what(), &error.to_string()),
        }
    }

    /// Links `package`'s world and optimizes it at `opt`, as a build does.
    /// `None` when that fails, which it reports.
    fn link(
        &mut self,
        world: &CheckedWorld<'_>,
        package: SourceRoot,
        opt: OptLevel,
    ) -> Option<LinkedMirProgram> {
        caught(|| {
            world
                .compile_linked_mir(opt)
                .map_err(|error| error.to_string())
        })
        .map_err(|message| {
            let viewpoint = Viewpoint::canonical(self.db);
            let package = viewpoint.display_package(package).to_string();
            self.report(
                &format!("compiling the program of `{package}` to MIR"),
                &message,
            );
        })
        .ok()
    }

    /// Prints the functions of `root`'s package in the linked `program`.
    fn linked_package(
        &mut self,
        program: &LinkedMirProgram,
        names: &LinkedNames<'_, '_>,
        root: SourceRoot,
        selects: &dyn Fn(&str) -> bool,
    ) {
        // A package without files has no code in a program.
        let Some(package) = names.package_of(root) else {
            return;
        };
        let functions = program.package(package).func_range.clone().map(|id| {
            let id = FuncId::new(id);
            (id, &program.func(id).1)
        });
        self.functions(&names.in_package(package), functions, selects);
    }

    fn functions<'m, 'db>(
        &mut self,
        lookup: &dyn BcuLookup<'db>,
        functions: impl Iterator<Item = (FuncId, &'m LocalFunc)>,
        selects: &dyn Fn(&str) -> bool,
    ) {
        let db = self.db;
        for (func_id, local_func) in functions {
            let mir = &local_func.body;
            let callee = InlineCallee::Func(func_id);
            let (name, kind) = match &local_func.key {
                FuncKey::Free { .. }
                | FuncKey::Method { .. }
                | FuncKey::InterfaceDefault { .. }
                | FuncKey::DefaultImplMethod { .. }
                | FuncKey::ImplMethod { .. } => {
                    (lookup.func_display_name(func_id), ItemKind::Function)
                }
                FuncKey::GlobalInit(global_id) => {
                    let name = match lookup.resolve_global(*global_id) {
                        Some(DeclRef::Source(binding)) => {
                            definition_display_name(db, Definition::Let(binding))
                        }
                        _ => lookup.func_display_name(func_id),
                    };
                    (name, ItemKind::GlobalInit)
                }
                FuncKey::PackageInit => (lookup.func_display_name(func_id), ItemKind::PackageInit),
                FuncKey::TestInit | FuncKey::TagThunk { .. } | FuncKey::FunctionTagThunk { .. } => {
                    continue;
                }
            };
            let selected = selects(&name)
                || (matches!(kind, ItemKind::GlobalInit)
                    && selects(&lookup.func_display_name(func_id)));
            if !selected {
                continue;
            }
            self.matched += 1;
            let processed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                if let Some(verification) = &mut self.verification {
                    verification.function_tree(lookup, &callee, mir);
                } else if let Some(stats) = &mut self.stats {
                    match kind {
                        ItemKind::Function => stats.functions += 1,
                        ItemKind::GlobalInit => stats.initializers += 1,
                        ItemKind::PackageInit => stats.package_inits += 1,
                    }
                    stats.function_tree(mir, false);
                } else {
                    self.text.push_str(&display_function(lookup, &callee, mir));
                    self.text.push('\n');
                }
            }));
            if let Some(verification) = &mut self.verification {
                for (function, message) in verification.structural.drain(..) {
                    self.compiler_bugs.push(format!(
                        "internal compiler error: the MIR of `{function}` fails the verifier: \
                         {message}"
                    ));
                    verification.structural_failures += 1;
                }
            }
            if let Err(panic) = processed {
                let message = panic_message(&*panic).map_or_else(
                    || "panicked".to_string(),
                    |message| format!("panicked: {message}"),
                );
                self.compiler_bugs.push(format!(
                    "internal compiler error: processing MIR of `{name}` failed: {message}"
                ));
            }
        }
    }

    /// Records that `what` failed. Only checked code gets this far, so it is
    /// a compiler bug.
    fn report(&mut self, what: &str, message: &str) {
        if let Some(stats) = &mut self.stats {
            stats.lowering_failures += 1;
        }
        if let Some(verification) = &mut self.verification {
            verification.lowering_failures += 1;
        }
        self.compiler_bugs
            .push(format!("internal compiler error: {what} failed: {message}"));
    }
}

enum ItemKind {
    Function,
    GlobalInit,
    PackageInit,
}

/// `run`, with a panic as its error.
fn caught<T>(run: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(run)).unwrap_or_else(|panic| {
        Err(panic_message(&*panic).map_or_else(
            || "panicked".to_string(),
            |message| format!("panicked: {message}"),
        ))
    })
}

/// A caught panic's message.
fn panic_message(panic: &(dyn std::any::Any + Send)) -> Option<String> {
    panic
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| panic.downcast_ref::<&str>().map(|s| (*s).to_string()))
}

/// The most sites listed per rule.
const SITES_PER_RULE: usize = 20;

/// What `--verify` found: per contract rule, the sites that break it and
/// those it cannot judge, and the bodies the structural verifier rejects.
#[derive(Default)]
struct Verification {
    bodies: usize,
    lowering_failures: usize,
    /// Bodies the structural verifier panicked on, not yet reported.
    structural: Vec<(String, String)>,
    structural_failures: usize,
    violations: BTreeMap<Rule, Vec<(String, Violation)>>,
    unjudged: BTreeMap<Rule, Vec<(String, Violation)>>,
}

impl Verification {
    fn function_tree<'db>(
        &mut self,
        lookup: &dyn BcuLookup<'db>,
        callee: &InlineCallee,
        function: &MirFunction,
    ) {
        self.check(lookup, Subject::Function { callee, function });
        for (index, lambda) in function.lambdas.iter().enumerate() {
            // The linker adds one without an identity to each function
            // written in Rust, for its use as a value. It is named by its
            // position, as the MIR printer names it.
            let (kind, ordinal) = lambda.synthetic.unwrap_or((
                SyntheticKind::Lambda,
                u32::try_from(index).expect("a lambda index fits"),
            ));
            let lambda_callee = InlineCallee::synthetic(callee.clone(), kind, ordinal);
            self.function_tree(lookup, &lambda_callee, lambda);
        }
    }

    fn check<'db>(&mut self, lookup: &dyn BcuLookup<'db>, subject: Subject<'_>) {
        let Subject::Function { callee, function } = subject;
        // A function written in Rust is checked as a declaration: it has no
        // body to count.
        match &function.kind {
            MirFunctionKind::Bytecode(_) => self.bodies += 1,
            MirFunctionKind::Builtin { .. } => {}
        }
        // The structural rules assert; a failure is a compiler bug, reported
        // with the function's name once the body is done.
        if let Err(panic) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            baml_db::baml_compiler2_mir::verify(lookup, subject);
        })) {
            let name = lookup.inline_callee_display_name(callee);
            self.structural.push((
                name,
                panic_message(&*panic).unwrap_or_else(|| "panicked".to_string()),
            ));
            // The contract rules assume well-formed MIR: counting them over a
            // body the structural rules reject could panic too.
            return;
        }
        let report = count_violations(lookup, subject);
        for violation in report.violations {
            self.violations
                .entry(violation.rule)
                .or_default()
                .push((report.function.clone(), violation));
        }
        for violation in report.unjudged {
            self.unjudged
                .entry(violation.rule)
                .or_default()
                .push((report.function.clone(), violation));
        }
    }

    fn render(&self, with_sites: bool, with_unjudged: bool) -> String {
        let mut text = String::new();
        let _ = writeln!(text, "bodies verified        {:>7}", self.bodies);
        let _ = writeln!(text, "lowering failures      {:>7}", self.lowering_failures);
        let _ = writeln!(
            text,
            "structural failures    {:>7}  (rules 1 to 16, asserted)",
            self.structural_failures
        );
        let _ = writeln!(text);
        let width = Rule::ALL
            .iter()
            .map(|rule| rule.name().len())
            .max()
            .unwrap_or(0);
        let _ = writeln!(
            text,
            "{:<width$}  {:>7}  {:>10}",
            "rule", "sites", "not judged"
        );
        for rule in Rule::ALL {
            let sites = self.violations.get(&rule).map_or(0, Vec::len);
            let unjudged = self.unjudged.get(&rule).map_or(0, Vec::len);
            let _ = writeln!(text, "{:<width$}  {sites:>7}  {unjudged:>10}", rule.name());
        }
        let _ = writeln!(text);
        for rule in Rule::ALL {
            let _ = writeln!(text, "{:<width$}  {}", rule.name(), rule.statement());
        }
        if with_unjudged {
            for (rule, sites) in &self.unjudged {
                let _ = writeln!(text, "\n{} ({} not judged)", rule.name(), sites.len());
                for (function, violation) in sites {
                    let _ = writeln!(
                        text,
                        "  {function} {}: {}",
                        violation.site, violation.detail
                    );
                }
            }
        }
        if !with_sites {
            return text;
        }
        let shown = if with_unjudged {
            usize::MAX
        } else {
            SITES_PER_RULE
        };
        for (rule, sites) in &self.violations {
            let _ = writeln!(text, "\n{} ({} sites)", rule.name(), sites.len());
            for (function, violation) in sites.iter().take(shown) {
                let _ = writeln!(
                    text,
                    "  {function} {}: {}",
                    violation.site, violation.detail
                );
            }
            if sites.len() > shown {
                let _ = writeln!(text, "  ... and {} more", sites.len() - shown);
            }
        }
        text
    }
}

/// Counts of the MIR constructs the compiler work is measured by, taken
/// from the lowered bodies and their declared local types.
#[derive(Default)]
struct Stats {
    functions: usize,
    lambdas: usize,
    initializers: usize,
    package_inits: usize,
    lowering_failures: usize,
    virtual_calls: BTreeMap<&'static str, usize>,
    make_virtual_function: usize,
    omitted: usize,
    omitted_compares: usize,
    intrinsics: BTreeMap<&'static str, usize>,
    intrinsics_with_omitted: usize,
    unknown_return: usize,
    unknown_named: usize,
    unknown_temporaries: usize,
    literal_locals: usize,
    narrows: usize,
    widens: usize,
    binary_ops: BTreeMap<String, usize>,
    unary_ops: BTreeMap<String, usize>,
    conversions: BTreeMap<String, usize>,
    null_tests: usize,
}

impl Stats {
    fn function_tree(&mut self, function: &MirFunction, is_lambda: bool) {
        if is_lambda {
            self.lambdas += 1;
        }
        if let MirFunctionKind::Bytecode(body) = &function.kind {
            self.body(body, function.arity);
        }
        for lambda in &function.lambdas {
            self.function_tree(lambda, true);
        }
    }

    fn body(&mut self, body: &MirFunctionBody, arity: usize) {
        for (index, local) in body.locals.iter().enumerate() {
            match &local.ty {
                RuntimeTy::Unknown if index == 0 => self.unknown_return += 1,
                RuntimeTy::Unknown if index <= arity || local.name.is_some() => {
                    self.unknown_named += 1;
                }
                RuntimeTy::Unknown => self.unknown_temporaries += 1,
                RuntimeTy::Literal(..) | RuntimeTy::EnumVariant(..) => self.literal_locals += 1,
                _ => {}
            }
        }
        let mut walk = StatsWalk { stats: self, body };
        for block in &body.blocks {
            let ControlFlow::Continue(()) = walk.visit_block(block);
        }
    }

    fn render(&self) -> String {
        let mut rows: Vec<(String, usize)> = Vec::new();
        let mut row = |label: &str, count: usize| rows.push((label.to_string(), count));
        row("functions", self.functions);
        row("lambdas", self.lambdas);
        row("global initializers", self.initializers);
        row("package $init functions", self.package_inits);
        row("lowering failures", self.lowering_failures);
        row("virtual_call", self.virtual_calls.values().sum());
        for kind in DISPATCH_KINDS {
            row(
                &format!("  dispatch operand declared {kind}"),
                self.virtual_calls.get(kind).copied().unwrap_or(0),
            );
        }
        row("make_virtual_function", self.make_virtual_function);
        row("<omitted> operands", self.omitted);
        row("  in == or != compares", self.omitted_compares);
        row("intrinsic statements", self.intrinsics.values().sum());
        for (name, count) in &self.intrinsics {
            row(&format!("  {name}"), *count);
        }
        row("  with an <omitted> operand", self.intrinsics_with_omitted);
        row(
            "unknown locals",
            self.unknown_return + self.unknown_named + self.unknown_temporaries,
        );
        row("  return place", self.unknown_return);
        row("  parameters and named locals", self.unknown_named);
        row("  compiler temporaries", self.unknown_temporaries);
        row("literal-typed locals", self.literal_locals);
        row("narrow", self.narrows);
        row("widen", self.widens);
        row("binary operators", self.binary_ops.values().sum());
        for (name, count) in sorted_by_count(&self.binary_ops) {
            row(&format!("  {name}"), count);
        }
        row("unary operators", self.unary_ops.values().sum());
        for (name, count) in sorted_by_count(&self.unary_ops) {
            row(&format!("  {name}"), count);
        }
        row("conversions", self.conversions.values().sum());
        for (name, count) in sorted_by_count(&self.conversions) {
            row(&format!("  {name}"), count);
        }
        row("is_type(_, null)", self.null_tests);

        let width = rows.iter().map(|(label, _)| label.len()).max().unwrap_or(0);
        let mut text = String::new();
        for (label, count) in rows {
            let _ = writeln!(text, "{label:<width$}  {count:>7}");
        }
        text
    }
}

/// Counts what the blocks of `body` hold.
struct StatsWalk<'a> {
    stats: &'a mut Stats,
    body: &'a MirFunctionBody,
}

impl MirVisitor<'_> for StatsWalk<'_> {
    fn visit_statement_kind(&mut self, kind: &StatementKind) -> ControlFlow<Infallible> {
        if let StatementKind::Intrinsic { op, args } = kind {
            *self
                .stats
                .intrinsics
                .entry(intrinsic_name(*op))
                .or_default() += 1;
            if args.iter().any(is_omitted) {
                self.stats.intrinsics_with_omitted += 1;
            }
        }
        self.super_statement_kind(kind)
    }

    fn visit_rvalue(&mut self, value: &Rvalue) -> ControlFlow<Infallible> {
        let stats = &mut *self.stats;
        match value {
            Rvalue::Narrow(_) => stats.narrows += 1,
            Rvalue::Widen(_) => stats.widens += 1,
            Rvalue::BinaryOp {
                op,
                kind,
                left,
                right,
            } => {
                if matches!(op, BinOp::Eq | BinOp::Ne) && (is_omitted(left) || is_omitted(right)) {
                    stats.omitted_compares += 1;
                }
                let name = op
                    .typed_name(*kind)
                    .map_or_else(|| format!("{kind} {op}"), str::to_string);
                *stats.binary_ops.entry(name).or_default() += 1;
            }
            Rvalue::UnaryOp { op, .. } => {
                *stats.unary_ops.entry(op.to_string()).or_default() += 1;
            }
            Rvalue::Convert { from, to, .. } => {
                *stats
                    .conversions
                    .entry(format!("{from}_to_{to}"))
                    .or_default() += 1;
            }
            Rvalue::IsType { .. } if value.null_test().is_some() => stats.null_tests += 1,
            Rvalue::MakeVirtualFunction { .. } => stats.make_virtual_function += 1,
            _ => {}
        }
        self.super_rvalue(value)
    }

    fn visit_terminator(&mut self, terminator: &Terminator) -> ControlFlow<Infallible> {
        if let Terminator::VirtualCall {
            args,
            ntypeargs,
            self_arg,
            ..
        } = terminator
        {
            let kind = args
                .get(ntypeargs + self_arg)
                .map_or("other", |operand| dispatch_kind(self.body, operand));
            *self.stats.virtual_calls.entry(kind).or_default() += 1;
        }
        self.super_terminator(terminator)
    }

    fn visit_operand(&mut self, operand: &Operand) -> ControlFlow<Infallible> {
        if is_omitted(operand) {
            self.stats.omitted += 1;
        }
        ControlFlow::Continue(())
    }
}

/// The kinds a virtual call's dispatch operand can be declared as.
const DISPATCH_KINDS: [&str; 8] = [
    "class",
    "interface",
    "type parameter",
    "union",
    "array/map",
    "primitive",
    "unknown",
    "other",
];

/// A map's entries, largest count first, then by key.
fn sorted_by_count<K: Clone + Ord>(counts: &BTreeMap<K, usize>) -> Vec<(K, usize)> {
    let mut entries: Vec<(K, usize)> = counts.iter().map(|(k, v)| (k.clone(), *v)).collect();
    entries.sort_by(|(left_key, left), (right_key, right)| {
        right.cmp(left).then_with(|| left_key.cmp(right_key))
    });
    entries
}

fn is_omitted(operand: &Operand) -> bool {
    matches!(operand, Operand::Constant(Constant::OmittedArg))
}

fn intrinsic_name(op: IntrinsicOp) -> &'static str {
    match op {
        IntrinsicOp::BindType { .. } => "bind_type",
        IntrinsicOp::ApplyTraceHook => "apply_trace_hook",
        IntrinsicOp::BuiltinTraceHook(_) => "builtin_trace_hook",
        IntrinsicOp::KeepAlive => "keep_alive",
    }
}

/// The declared type of the local an operand reads, when it reads one.
fn operand_ty<'b>(body: &'b MirFunctionBody, operand: &Operand) -> Option<&'b RuntimeTy> {
    match operand {
        Operand::Copy(place) | Operand::Move(place) => match place {
            Place::Local(local) | Place::Deref(CellId::Local(local)) => {
                Some(&body.local(*local).ty)
            }
            Place::Field { .. } | Place::Index { .. } | Place::Capture(_) | Place::Deref(_) => None,
        },
        Operand::Constant(_) => None,
    }
}

/// The kind of type a virtual call's dispatch operand is declared as.
fn dispatch_kind(body: &MirFunctionBody, operand: &Operand) -> &'static str {
    if let Operand::Constant(constant) = operand {
        return match constant {
            Constant::Int(_)
            | Constant::Bigint(_)
            | Constant::Float(_)
            | Constant::String(_)
            | Constant::Bool(_)
            | Constant::Null => "primitive",
            _ => "other",
        };
    }
    match operand_ty(body, operand) {
        Some(RuntimeTy::Class(..)) => "class",
        Some(RuntimeTy::Interface(..)) => "interface",
        Some(RuntimeTy::TypeVar(_) | RuntimeTy::AssociatedTypeProjection { .. }) => {
            "type parameter"
        }
        Some(RuntimeTy::Union(_)) => "union",
        Some(RuntimeTy::List(_) | RuntimeTy::Map { .. }) => "array/map",
        Some(
            RuntimeTy::Int
            | RuntimeTy::Bigint
            | RuntimeTy::Float
            | RuntimeTy::String
            | RuntimeTy::Bool
            | RuntimeTy::Null
            | RuntimeTy::Uint8Array
            | RuntimeTy::Literal(..),
        ) => "primitive",
        Some(RuntimeTy::Unknown) => "unknown",
        _ => "other",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(path: &Path, functions: &[&str], stats: bool) -> MirArgs {
        MirArgs {
            path: Some(path.to_path_buf()),
            expression: None,
            functions: functions.iter().map(|name| (*name).to_string()).collect(),
            package: None,
            all_packages: false,
            opt: MirOpt::O0,
            stats,
            verify: false,
            unjudged: false,
        }
    }

    fn dump(source: &str, functions: &[&str], stats: bool) -> Dump {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("probe.baml");
        std::fs::write(&file, source).unwrap();
        args(&file, functions, stats).dump(None).unwrap()
    }

    fn printed(dump: Dump) -> String {
        match dump {
            Dump::Printed {
                text,
                compiler_bugs,
            } => {
                assert!(compiler_bugs.is_empty(), "{compiler_bugs:?}");
                text
            }
            Dump::Refused(diagnostics) => panic!("refused:\n{diagnostics}"),
        }
    }

    #[test]
    fn prints_the_selected_function() {
        let text = printed(dump(
            "function add(a: int, b: int) -> int { a + b }\nfunction other() -> int { 1 }\n",
            &["add"],
            false,
        ));
        insta::assert_snapshot!(text, @"
        fn user.add(a: int, b: int) -> int {
            // Locals:
            let _0: int // _0 // return
            let _1: int // a // param
            let _2: int // b // param

            bb0: {
                _0 = int_add copy _1, copy _2;
                goto -> bb1;
            }

            bb1: {
                return;
            }
        }
        ");
    }

    #[test]
    fn a_path_after_function_is_the_path() {
        #[derive(clap::Parser)]
        struct Cli {
            #[command(flatten)]
            mir: MirArgs,
        }
        let cli = <Cli as clap::Parser>::try_parse_from([
            "mir",
            "--function",
            "main",
            "--function",
            "other",
            "some.baml",
        ])
        .unwrap();
        assert_eq!(cli.mir.path.as_deref(), Some(Path::new("some.baml")));
        assert_eq!(cli.mir.functions, ["main", "other"]);
    }

    #[test]
    fn a_checker_error_is_reported_not_lowered() {
        let Dump::Refused(diagnostics) = dump("function f() -> int { \"x\" }\n", &[], false) else {
            panic!("a program with a type error was lowered");
        };
        assert!(diagnostics.contains("mismatched types"), "{diagnostics}");
        assert!(!diagnostics.contains("PANICKED"), "{diagnostics}");
    }

    #[test]
    fn stats_count_the_lowered_constructs() {
        let text = printed(dump(
            "function f(a: int, b: int) -> bool { a == b && a < b }\n",
            &[],
            true,
        ));
        insta::assert_snapshot!(text, @"
        functions                                         1
        lambdas                                           0
        global initializers                               0
        package $init functions                           0
        lowering failures                                 0
        virtual_call                                      0
          dispatch operand declared class                 0
          dispatch operand declared interface             0
          dispatch operand declared type parameter        0
          dispatch operand declared union                 0
          dispatch operand declared array/map             0
          dispatch operand declared primitive             0
          dispatch operand declared unknown               0
          dispatch operand declared other                 0
        make_virtual_function                             0
        <omitted> operands                                0
          in == or != compares                            0
        intrinsic statements                              0
          with an <omitted> operand                       0
        unknown locals                                    0
          return place                                    0
          parameters and named locals                     0
          compiler temporaries                            0
        literal-typed locals                              0
        narrow                                            0
        widen                                             0
        binary operators                                  2
          int_eq                                          1
          int_lt                                          1
        unary operators                                   0
        conversions                                       0
        is_type(_, null)                                  0
        ");
    }

    #[test]
    fn verify_counts_the_sites_that_break_each_rule() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("probe.baml");
        std::fs::write(&file, "function f(a: int?, b: int) -> int { a ?? b }\n").unwrap();
        let mut args = args(&file, &[], false);
        args.verify = true;
        let text = printed(args.dump(None).unwrap());
        let row = |rule: Rule| {
            text.lines()
                .find(|line| line.split_whitespace().next() == Some(rule.name()))
                .and_then(|line| line.split_whitespace().nth(1))
                .and_then(|count| count.parse::<usize>().ok())
                .unwrap_or_else(|| panic!("no row for {}:\n{text}", rule.name()))
        };
        // `a ?? b` tests `a` with `is_type(_, null)`, never `== null`: every
        // rule has its row, and none has a site.
        for rule in Rule::ALL {
            assert_eq!(row(rule), 0, "{text}");
        }
        // The rows are printed whatever was verified: `f` was.
        assert!(
            text.lines().any(|line| {
                line.split_whitespace().collect::<Vec<_>>() == ["bodies", "verified", "1"]
            }),
            "{text}"
        );
    }

    /// What `functions` print of `source` at `opt`.
    fn at(opt: MirOpt, source: &str, functions: &[&str]) -> String {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("probe.baml");
        std::fs::write(&file, source).unwrap();
        let mut args = args(&file, functions, false);
        args.opt = opt;
        printed(args.dump(None).unwrap())
    }

    /// O1 and O2 are the program a build compiles: only the optimizer that
    /// runs on it inlines, from the standard library too.
    #[test]
    fn o2_prints_the_linked_program() {
        let source = "function double(x: int) -> int { x * 2 }\n\
                      function main() -> int { double(21) + [1, 2].length() }\n";
        for opt in [MirOpt::O0, MirOpt::O1] {
            let text = at(opt, source, &["main"]);
            assert!(text.contains("call const fn user.double("), "{text}");
        }
        insta::assert_snapshot!(at(MirOpt::O2, source, &["main"]), @"
        fn user.main() -> int {
            // Locals:
            let _0: int // _0 // return
            let _1: int
            let _2: int[]

            bb0: {
                _2 = [const 1_i64, const 2_i64]: int[];
                _1 = len(_2);
                _0 = int_add const 42_i64, copy _1;
                return;
            }
        }
        ");
    }

    #[test]
    fn a_linked_program_is_selected_counted_and_verified_by_package() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("probe.baml");
        std::fs::write(&file, "function main() -> int { [1].length() }\n").unwrap();
        for opt in [MirOpt::O1, MirOpt::O2] {
            let args = |functions: &[&str]| {
                let mut args = args(&file, functions, false);
                args.opt = opt;
                args
            };
            let mut push = args(&["Array.push"]);
            push.package = Some("baml".to_owned());
            let text = printed(push.dump(None).unwrap());
            assert!(text.starts_with("fn baml.Array.push("), "{text}");
            assert_eq!(text.matches("\nfn ").count(), 0, "{text}");

            let mut stats = args(&[]);
            stats.stats = true;
            let text = printed(stats.dump(None).unwrap());
            let row = text.lines().next().unwrap();
            assert_eq!(
                row.split_whitespace().collect::<Vec<_>>(),
                ["functions", "1"]
            );

            let mut verify = args(&[]);
            verify.verify = true;
            let text = printed(verify.dump(None).unwrap());
            assert!(
                text.lines().any(|line| {
                    line.split_whitespace().collect::<Vec<_>>() == ["bodies", "verified", "1"]
                }),
                "{text}"
            );
        }
    }

    #[test]
    fn a_global_is_selected_by_the_name_its_initializer_prints_under() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("probe.baml");
        std::fs::write(&file, "const X = 1\nfunction main() -> int { X + 1 }\n").unwrap();
        for selector in ["X", "user.X", "$init_let.user.X"] {
            let text = printed(args(&file, &[selector], false).dump(None).unwrap());
            assert!(
                text.contains("fn $init_let.user.X()"),
                "{selector}:\n{text}"
            );
            assert!(!text.contains("user.main"), "{selector}:\n{text}");
        }
    }
}
